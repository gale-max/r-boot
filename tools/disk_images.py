"""Build two independent QEMU fixtures with standard Linux filesystem tools."""
from host import LINUX
from pathlib import Path
import os
import shutil
import subprocess as sp
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
MIB = 1 << 20


def build():
    local = TARGET / "tools/local/usr/bin"
    os.environ["PATH"] = str(local) + os.pathsep + os.environ["PATH"]
    if not shutil.which("mcopy"):
        tools = TARGET / "tools"
        tools.mkdir(exist_ok=True)
        sp.run(["apt-get", "download", "mtools"], cwd=tools, check=True)
        sp.run(["dpkg-deb", "-x", str(next(tools.glob("mtools*.deb"))), "local"],
               cwd=tools, check=True)
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        work = Path(tmp)

        def run(*args, data=None):
            proc = sp.run(args, input=data, cwd=work, capture_output=True)
            if proc.returncode:
                raise RuntimeError((args, proc.stdout[-400:], proc.stderr[-400:]))

        boot = work / "root/boot"
        boot.mkdir(parents=True)
        for name in ("Image", "initrd"):
            shutil.copyfile(TARGET / name, boot / name)
        import gzip
        from fit_tool import build as make_fit
        image = (boot / "Image").read_bytes()
        (boot / "Image.gz").write_bytes(gzip.compress(image,mtime=0))
        (boot / "linux.itb").write_bytes(make_fit(image,None,(boot / "initrd").read_bytes()))
        (boot / "Long Boot Name.txt").write_bytes(b"RBoot filesystem fixture\n")
        (boot / "extlinux").mkdir()
        shutil.copyfile(ROOT / "bsp/qemu_virt/extlinux.conf",boot / "extlinux/extlinux.conf")
        (boot / "empty").touch()
        (boot / "pattern.bin").write_bytes(bytes(range(256))*65 + b"tail")
        for scheme in ("gpt-ext4", "mbr-fat32"):
            part = work / scheme
            dest = work / (scheme + ".raw")
            with dest.open("xb") as f:
                f.truncate(128*MIB)
            with part.open("xb") as f:
                f.truncate(96*MIB)
            if scheme.startswith("gpt"):
                run("sgdisk", "-o", "-n", "1:2048:198655", "-t", "1:8300",
                    "-c", "1:RBOOT", dest)
                run("mkfs.ext4", "-q", "-F", "-b", "4096", "-d", "root", part)
                run("e2fsck", "-fn", part)
            else:
                run("sfdisk", "--no-reread", "--no-tell-kernel", dest,
                    data=b"label: dos\nstart=2048, size=196608, type=c, bootable\n")
                run("mkfs.fat", "-F", "32", "-s", "2", part)
                run("mcopy", "-s", "-i", part, boot, "::/")
                run("fsck.fat", "-n", part)
            with dest.open("r+b") as disk, part.open("rb") as image:
                disk.seek(MIB)
                shutil.copyfileobj(image, disk, MIB)
            if scheme.startswith("gpt"):
                run("sgdisk", "-v", dest)
            dest.replace(TARGET / dest.name)
            print("created", dest.name, flush=True)


if __name__ == "__main__":
    if "--filesystems-only" not in sys.argv:
        sp.run([sys.executable, "tools/initrd.py"], cwd=ROOT, check=True)
    if sys.platform == "win32":
        sp.run(LINUX + ["python3", "tools/disk_images.py", "--filesystems-only"],
               cwd=ROOT, check=True)
    else:
        build()
