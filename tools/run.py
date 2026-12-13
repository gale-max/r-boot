"""Launch the fixed ARM64 virt board interactively or over a loopback serial socket."""
import contextlib
import pathlib
import socket
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"

sys.path.insert(0, str(ROOT))
from bsp.qemu_virt.board import command


@contextlib.contextmanager
def machine(args=None):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(10)
        serial = f"tcp:127.0.0.1:{listener.getsockname()[1]}"
        proc = subprocess.Popen((args or command(TARGET)) + ["-serial", serial], cwd=ROOT)
        try:
            with listener.accept()[0] as conn:
                def exchange(cmd="", marker=None, timeout=None):
                    if cmd:
                        conn.sendall((cmd + "\r").encode())
                    out = bytearray()
                    deadline = time.monotonic() + (timeout or 130)
                    while not out.endswith(b"=> "):
                        conn.settimeout(max(0.1, min(timeout or (10 if not cmd else 130), deadline - time.monotonic())))
                        data = conn.recv(8192)
                        if not data:
                            raise EOFError(cmd)
                        out.extend(data)
                        if b"panicked at" in out:
                            raise RuntimeError(out[-512:])
                        if marker and (marker in out or b"Kernel panic" in out or b"RBOOT_HANDOFF_FAIL" in out):
                            break
                        if time.monotonic() > deadline:
                            raise TimeoutError(cmd)
                    return out.decode(errors="replace").replace("\r", "")
                yield exchange
        finally:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    if len(sys.argv) == 1:
        sys.exit(subprocess.call(command(TARGET), cwd=ROOT))
    with machine() as exchange:
        print(exchange(), end="")
        for cmd in sys.argv[1:]:
            print(exchange(cmd, b"RBOOT_USERSPACE_OK"), end="")
