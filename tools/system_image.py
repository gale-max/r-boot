"""Create a signed Linux FIT and a real, read-only SquashFS system fixture."""
from host import LINUX
import argparse
import gzip
import hashlib
import subprocess as sp
import tempfile
from pathlib import Path
from fit_tool import build, ROOT

TARGET = ROOT / "target"
HASH = "0f7da92ca19e6b87b8f0a250e3ce84cc8335c16b2369b18d96f68cc486d638b8"
URL = "https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/aarch64/netboot/initramfs-virt"


def alpine():
    path = TARGET / "virt-init.gz"
    if not path.exists():
        sp.run(["curl","-fsSL","--retry","2",URL,"-o",str(path)],check=True)
    raw=path.read_bytes()
    if hashlib.sha256(raw).hexdigest()!=HASH:
        raise ValueError("expected the Alpine 6.12.115-0-virt initramfs")
    data=gzip.decompress(raw)
    files={}
    i=0
    while data[i:i+6]==b"070701":
        n=int(data[i+94:i+102],16)
        length=int(data[i+54:i+62],16)
        name=data[i+110:i+110+n-1].decode()
        i=(i+110+n+3)&~3
        files[Path(name).name]=data[i:i+length]
        i=(i+length+3)&~3
    return files


def fixture(version,hang):
    source=alpine()
    base={"bin/busybox":source["busybox"],"lib/ld-musl-aarch64.so.1":source["ld-musl-aarch64.so.1"]}
    init=bytearray()

    def entry(name,mode,body=b"",major=0,minor=0):
        fields=[len(init)+1,mode,0,0,1,0,len(body),0,0,major,minor,len(name)+1,0]
        for part in [("070701"+"".join(f"{n:08x}" for n in fields)+name).encode()+b"\0",body]:
            init.extend(part)
            init.extend(bytes(-len(init)%4))

    for name in ("bin","dev","sys","proc","lib","new"):
        entry(name,0o40755)
    entry("dev/console",0o20600,major=5,minor=1)
    for path,body in base.items():
        entry(path,0o100755,body)
    for mod in ("virtio_mmio.ko","virtio_blk.ko","squashfs.ko"):
        entry(mod,0o100644,source[mod])
    entry("init",0o100755,(ROOT/"linux/init").read_bytes().replace(b"@VERSION@",str(version).encode()))
    entry("TRAILER!!!",0)
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        work=Path(tmp)
        for name in ("bin","lib","sbin","etc","sys","proc","dev","tmp"):
            (work/name).mkdir()
        for path,body in base.items():
            (work/path).write_bytes(body)
        (work/"etc/rboot-version").write_text(str(version)+"\n",newline="\n")
        (work/"sbin/init").write_bytes((ROOT/"linux/health").read_bytes())
        if hang:
            (work/"etc/hang").touch()
        sp.run(LINUX + ["bash","-ec",
                'tool=$(command -v mksquashfs || echo target/tools/local/usr/bin/mksquashfs); if ! test -x "$tool"; then (mkdir -p target/tools; cd target/tools; apt-get download squashfs-tools; dpkg-deb -x squashfs-tools*.deb local); fi; if ldd "$tool" | grep -q "liblzo2.*not found" && ! test -e target/tools/local/lib/x86_64-linux-gnu/liblzo2.so.2; then (cd target/tools; apt-get download liblzo2-2; dpkg-deb -x liblzo2*.deb local); fi; LD_LIBRARY_PATH=target/tools/local/lib/x86_64-linux-gnu "$tool" "$1" "$1.sq" -all-root -all-time 0 -mkfs-time 0 -noappend -processors 2 -no-progress -quiet -no-xattrs -action "mode(0755)@type(f)"',
                "sh",work.relative_to(ROOT).as_posix()],cwd=ROOT,check=True)
        sq=Path(str(work)+".sq")
        fs=sq.read_bytes()
        sq.unlink()
    return gzip.compress(init,mtime=0),fs


def package(version,hang=False,kernel=TARGET/"Image",initrd=None,rootfs=None):
    if initrd and rootfs:
        rd,fs=initrd.read_bytes(),rootfs.read_bytes()
    elif initrd or rootfs:
        raise ValueError("supply both --initrd and --rootfs")
    else:
        rd,fs=fixture(version,hang)
    if not fs.startswith(b"hsqs") or len(fs)>32<<20 or len(fs)%512:
        raise ValueError("expected sector-aligned SquashFS up to 32 MiB")
    image=kernel.read_bytes()
    if image[56:60]!=b"ARMd":
        raise ValueError("expected ARM64 Image")
    data=build(image,version,rd,rootfs=fs)
    if len(data)>48<<20:
        raise ValueError("FIT exceeds slot")
    out=TARGET/f"system-{version}{'-hang' if hang else ''}.itb"
    out.write_bytes(data)
    print(out,len(data),flush=True)
    return out


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("version",type=int)
    parser.add_argument("--hang",action="store_true",help="test-only failed health check")
    parser.add_argument("--kernel",type=Path,default=TARGET/"Image")
    parser.add_argument("--initrd",type=Path)
    parser.add_argument("--rootfs",type=Path)
    package(**vars(parser.parse_args()))
