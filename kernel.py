"""Extract the specific Alpine ARM64 EFI zboot fixture used for this test."""
import hashlib
from pathlib import Path
import subprocess
import zlib

target = Path(__file__).resolve().parent / "target"
target.mkdir(exist_ok=True)
src = target / "vmlinuz"
if not src.exists():
    subprocess.run(["curl.exe", "-fSL", "--retry", "2",
                    "https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/aarch64/netboot/vmlinuz-virt",
                    "-o", str(src)], check=True)
data = src.read_bytes()
if hashlib.sha256(data).hexdigest() != "ebf299aa6829b15166008db24b076ac0a8b3e778c72ed66be488742aaf05d741":
    raise SystemExit("Alpine fixture changed or incomplete. Supply an uncompressed ARM64 target/Image.")
kernel = zlib.decompress(data[data.index(b"\x1f\x8b\x08"):], 31)
if kernel[56:60] != b"ARMd" or len(kernel) != 34734080:
    raise SystemExit("Unexpected Image header")
dest = target / "Image"
if dest.exists() and dest.read_bytes() != kernel:
    raise SystemExit("Preserving existing Image")
dest.write_bytes(kernel)
print("Image", len(kernel), hashlib.sha256(kernel).hexdigest())
