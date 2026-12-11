import fcntl
import os
import pty
import select
import signal
import subprocess
import sys
import termios
import time


def take_control():
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


if sys.argv[1] == "--child":
    saved = termios.tcgetattr(0)
    signal.signal(signal.SIGINT, lambda *_: None)
    result = subprocess.run(sys.argv[2:])
    # A normal read consumes Darwin's PENDIN state after canonical mode is restored.
    print("native command returned", flush=True)
    assert os.read(0, 128) == b"terminal-probe\n", "terminal did not accept a normal input line"
    restored = termios.tcgetattr(0)
    assert restored == saved, f"terminal attributes changed: {saved!r} -> {restored!r}"
    print("terminal restored", flush=True)
    sys.exit(result.returncode)

mode = sys.argv[1]
ready = sys.argv[2].encode()
expected = int(sys.argv[3])
master, slave = pty.openpty()
try:
    with subprocess.Popen(
        [sys.executable, __file__, "--child", *sys.argv[4:]],
        stdin=slave, stdout=slave, stderr=slave,
        start_new_session=True,
        preexec_fn=take_control,
    ) as child:
        transcript = bytearray()
        replies = {
            b"\x1b]11;?\x1b\\": b"\x1b]11;rgb:0000/0000/0000\x1b\\",
            b"\x1b[6n": b"\x1b[1;1R",
        }
        sent = False
        checked = False
        deadline = time.monotonic() + 10
        try:
            while time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    chunk = os.read(master, 8192)
                    if not chunk:
                        break
                    transcript.extend(chunk)
                if child.poll() is not None:
                    if not select.select([master], [], [], 0)[0]:
                        break
                    continue
                for query in list(replies):
                    if query in transcript:
                        os.write(master, replies.pop(query))
                if not sent and ready in transcript:
                    # The question may be rendered before chezmoi enters its input mode.
                    if mode == "prompt" and termios.tcgetattr(slave)[3] & termios.ICANON:
                        continue
                    os.write(master, b"\x03")
                    sent = True
                if sent and not checked and b"native command returned" in transcript:
                    os.write(master, b"terminal-probe\n")
                    checked = True
            status = child.wait(timeout=max(deadline - time.monotonic(), 0.1))
            assert sent and checked and b"terminal restored" in transcript and status == expected, (
                status, transcript.decode(errors="replace")
            )
            sys.stdout.buffer.write(transcript)
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
finally:
    os.close(master)
    os.close(slave)
