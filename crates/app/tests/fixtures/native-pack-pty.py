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


program, root = sys.argv[1:]
root = Path(root)
env = {
    "TERM": "xterm-256color",
    "NO_COLOR": "1",
    "HOME": str(root / "home"),
    "PATH": f"{root}/bin:/usr/bin:/bin",
    "TMPDIR": str(root),
}
if "LLVM_PROFILE_FILE" in os.environ:
    env["LLVM_PROFILE_FILE"] = os.environ["LLVM_PROFILE_FILE"]


def interact(args, steps, code=0):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 110, 0, 0))
    saved = termios.tcgetattr(master)
    proc = subprocess.Popen(
        [program, "--lang", "zh", "pack", *args], cwd=root / "home", env=env,
        stdin=slave, stdout=slave, stderr=slave,
        start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
    )
    trace = bytearray()
    position = 0
    deadline = time.monotonic() + 8
    try:
        for label, reply in steps:
            token = label.encode()
            while (found := trace.find(token, position)) < 0:
                ready, _, _ = select.select([master], [], [], max(0, deadline - time.monotonic()))
                assert ready, trace.decode(errors="replace")
                trace.extend(os.read(master, 65536))
            position = found + len(token)
            if callable(reply):
                reply = reply()
            if reply:
                os.write(master, reply)
        while proc.poll() is None and time.monotonic() < deadline:
            if select.select([master], [], [], 0.05)[0]:
                try:
                    chunk = os.read(master, 65536)
                    if not chunk:
                        break
                    trace.extend(chunk)
                except OSError:
                    break
        assert proc.wait(timeout=2) == code, trace.decode(errors="replace")
        assert termios.tcgetattr(master) == saved
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(slave)
        os.close(master)


source_prompt = "能力包来源"
native_prompt = "Native fixture prompt"
handoff = [("╭─ 升级方式", None)]
interact(["upgrade", "owner/pack"], handoff + [("\r\n╰ ", b"\x1b")])
interact(["upgrade", "owner/pack"], handoff + [("\r\n╰ ", b"\r"), (native_prompt, b"done\n")], 23)

lock = root / "home/.agents/.skill-lock.json"
original = lock.read_bytes()


def change_selected_pack():
    lock.write_text('{"version":3,"skills":{"demo":{"source":"other/pack"}}}')
    return b"\r"


# Spec migration (interaction.md): preview-stale refusal before native handoff exits 4
# (previously 1); prompt, terminal restoration, and zero-write guard checks remain intact.
interact(["upgrade", "owner/pack"], handoff + [("\r\n╰ ", change_selected_pack), ("安装记录已变化", None)], 4)
lock.write_bytes(original)
interact(["native", "update"], [(native_prompt, b"cancel\n")])
interact(["native", "update", "--source", "owner/pack"], [(native_prompt, b"cancel\n")])
interact(["native", "add"], [(source_prompt, b"\n")])
interact(["native", "add"], [(source_prompt, b"owner/pack\n"), (native_prompt, b"cancel\n")])
interact(["native", "add", "owner/pack", "--global", "--agent", "codex"], [(native_prompt, b"cancel\n")])
interact(["native", "remove"], [(native_prompt, b"cancel\n")])
interact(["install"], [(source_prompt, b"owner/pack\n"), (native_prompt, b"cancel\n")])
