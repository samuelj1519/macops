import errno
import fcntl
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
saved = termios.tcgetattr(slave)
process = subprocess.Popen(
    [program, "cap", "pack"],
    stdin=slave,
    stdout=slave,
    stderr=slave,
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
    steps = [
        ("╭─ 能力包", b"2\r"),
        ("╭─ 选择技能包宿主", b"1\r"),
    ]
    if scenario == "cancel":
        steps.extend([
            ("╭─ 宿主能力包", b"1\r"),
            ("来源仓库或本地绝对目录", b"owner/pack\r"),
            ("Native fixture confirmation [y/N]", b"n\r"),
            ("↵ 返回", b"\r"),
        ])
    else:
        assert scenario == "manage"
        steps.extend([
            ("╭─ Claude Code 配置目录", b"1\r"),
            ("╭─ 宿主能力包", b"2\r"),
            ("╭─ 已安装的能力包", b"1\r"),
            ("╭─ 能力包 · owner/pack", b"1\r"),
            ("↵ 返回", b"\r"),
            ("╭─ 已安装的能力包", b"1\r"),
            ("╭─ 能力包 · owner/pack", b"2\r"),
            ("↵ 返回", b"\r"),
            ("╭─ 已安装的能力包", b"\r"),
        ])
    steps.extend([
        ("╭─ 宿主能力包", b"\x1b"),
        ("╭─ 能力包", b"\x1b"),
    ])
    for text, answer in steps:
        consumed = read_until(text, consumed)
        if text.startswith("╭─ "):
            consumed = read_until("\r\n╰ ", consumed)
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
    assert process.wait(timeout=1) == 0, transcript.decode(errors="replace")
    assert termios.tcgetattr(slave) == saved
finally:
    if process.poll() is None:
        process.kill()
        process.wait()
    os.close(slave)
    os.close(master)
