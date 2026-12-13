import errno
import fcntl
import json
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path


program, fixture, scenario = sys.argv[1:]
root = Path(fixture)
home = root / "home"
environment = {
    "TERM": "xterm-256color",
    "NO_COLOR": "1",
    "HOME": str(home),
    "PATH": f"{root}/bin:/usr/bin:/bin",
    "TMPDIR": str(root),
}
if "LLVM_PROFILE_FILE" in os.environ:
    environment["LLVM_PROFILE_FILE"] = os.environ["LLVM_PROFILE_FILE"]

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 140, 0, 0))
saved = termios.tcgetattr(master)
shared = scenario in ("skills", "gh-skill", "local")
if scenario == "escape":
    args = ["pack"]
elif scenario in ("cancel", "manage"):
    args = ["--lang", "zh", "pack"]
else:
    manager = "skills" if scenario in ("local", "incomplete") else scenario
    args = ["pack", "list", "--manager", manager]

process = subprocess.Popen(
    [program, *args],
    stdin=slave,
    stdout=slave,
    stderr=slave,
    start_new_session=True,
    preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
    env=environment,
    cwd=home,
)
transcript = bytearray()
deadline = time.monotonic() + 10


def read_until(label, offset):
    token = label.encode()
    while (position := transcript.find(token, offset)) < 0:
        ready, _, _ = select.select([master], [], [], max(0, deadline - time.monotonic()))
        assert ready, transcript.decode(errors="replace")
        transcript.extend(os.read(master, 65536))
    return position + len(token)


try:
    consumed = 0
    if scenario == "escape":
        steps = [("Specific host", b"\x1b")]
    elif scenario in ("invalid", "incomplete"):
        steps = []
    elif shared:
        source = "/tmp/pack" if scenario == "local" else "owner/pack"
        steps = [
            (source, b"\r"),
            ("View members", b"\x1b"),
            (source, b"\x1b"),
        ]
    else:
        steps = [
            ("╭─ 能力包", b"2\r"),
            ("╭─ 选择技能包宿主", b"2\r"),
        ]
        if scenario == "cancel":
            steps.extend([
                ("╭─ Continue", b"1\r"),
                ("能力包来源", b"owner/pack\r"),
                ("Native fixture confirmation [y/N]", b"n\r"),
            ])
        else:
            assert scenario == "manage"
            steps.extend([
                ("╭─ Continue", b"1\r"),
                ("╭─ 能力包 · owner/pack", b"1\r"),
                ("╭─ Continue", b"1\r"),
                ("╭─ 能力包 · owner/pack", b"2\r"),
            ])
        steps.extend([
            ("╭─ Continue", b"\x1b"),
        ])
    for text, answer in steps:
        consumed = read_until(text, consumed)
        if shared or scenario == "escape" or text.startswith("╭─ "):
            consumed = read_until("\r\n╰ ", consumed)
        if text == "View members":
            frame = transcript[:consumed]
            assert b"Upgrade pack" in frame, frame
            assert b"Agent invocation matrix" in frame, frame
            if scenario == "gh-skill":
                assert b"Uninstall pack" not in frame, frame
                assert b"gh skill update demo --dir" in frame, frame
            else:
                assert b"Uninstall pack" in frame, frame
                lock = json.loads((home / ".agents/.skill-lock.json").read_text())
                raw_source = lock["skills"]["demo"]["source"]
                cmd = f"npx skills update --global --source {raw_source}"
                assert cmd.encode() in frame, frame
        os.write(master, answer)

    while process.poll() is None:
        remaining = deadline - time.monotonic()
        assert remaining > 0, transcript.decode(errors="replace")
        ready, _, _ = select.select([master], [], [], min(0.05, remaining))
        if ready:
            try:
                transcript.extend(os.read(master, 65536))
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
    expected = 1 if scenario == "invalid" else 0
    assert process.wait(timeout=1) == expected, transcript.decode(errors="replace")
    while select.select([master], [], [], 0)[0]:
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        transcript.extend(chunk)
    if scenario == "invalid":
        assert b"Manager must be skills or gh-skill" in transcript, transcript
    if scenario == "incomplete":
        lines = transcript.decode(errors="replace").replace("▍ ", "")
        assert "Vercel skills lock format could not be verified" in " ".join(lines.split()), lines
    assert termios.tcgetattr(master) == saved
finally:
    if process.poll() is None:
        process.kill()
        process.wait()
    os.close(master)
    os.close(slave)
