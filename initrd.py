"""Create a tiny newc initramfs with a freestanding AArch64 Linux /init."""
import pathlib
import subprocess

archive = bytearray()

def append(data):
    archive.extend(data)
    archive.extend(bytes(-len(archive) % 4))

def entry(name, mode, content=b"", major=0, minor=0):
    fields = [len(archive)+1, mode, 0, 0, 1, 0, len(content), 0, 0,
              major, minor, len(name)+1, 0]
    append(("070701" + "".join(f"{n:08x}" for n in fields) + name).encode()+b"\0")
    append(content)

if __name__ == "__main__":
    subprocess.run(["rustc", "--target", "aarch64-unknown-none-softfloat", "-O",
                    "-C", "strip=symbols", "init.rs", "-o", "target/init"], check=True)
    entry("dev", 0o40755)
    entry("dev/console", 0o20600, major=5, minor=1)
    entry("init", 0o100755, pathlib.Path("target/init").read_bytes())
    entry("TRAILER!!!", 0)
    pathlib.Path("target/initrd").write_bytes(archive)
    print(f"initrd size 0x{len(archive):x}")
