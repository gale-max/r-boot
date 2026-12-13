"""Start the guest recovery HTTP service. All HTTP handling runs in RBoot."""
import argparse
from pathlib import Path
import subprocess as sp
from run import TARGET, ROOT


def flash_drive(flash):
    flash=Path(flash)
    if not flash.exists():
        with flash.open("xb") as f:
            for _ in range(64):
                f.write(b"\xff" * (1<<20))
    if flash.stat().st_size != 64<<20:
        raise ValueError("expected a 64 MiB pflash file")
    return ["-drive",f"if=pflash,unit=1,format=raw,file={flash.resolve()},cache=writeback"]


def system_drive(path):
    import struct
    disk=Path(path).resolve()
    # Two root partitions followed by two FIT partitions and a 1 MiB prefix.
    if not disk.exists():
        mbr=bytearray(512)
        mbr[:8]=b"RBSYS001"
        for i,(start,size) in enumerate([(1,32),(33,32),(65,48),(113,48)]):
            struct.pack_into("<4xB3xII",mbr,446+16*i,0x83,start*2048,size*2048)
        mbr[510:]=b"\x55\xaa"
        with disk.open("xb") as f:
            f.write(mbr)
            f.truncate(161<<20)
    with disk.open("rb") as f:
        if disk.stat().st_size!=161<<20 or f.read(8)!=b"RBSYS001":
            raise ValueError("requires a dedicated RBoot system disk")
    return ["-global","virtio-mmio.force-legacy=false",
            "-drive",f"if=none,id=sys,file={disk},format=raw,cache=writethrough",
            "-device","virtio-blk-device,drive=sys","-device","i6300esb,addr=5",
            "-action","watchdog=reset"]


def board(port, flash, *, web=True, bios="target/rboot.bin",system=None,normal=False):
    args=["qemu-system-aarch64","-M","virt,highmem=off","-cpu","cortex-a57",
          "-m","256M","-bios",str(bios),"-nographic","-monitor","none",
          *flash_drive(flash),
          "-netdev",f"user,id=u,hostfwd=tcp:127.0.0.1:{port}-:8080",
          "-device","e1000,netdev=u,mac=52:54:00:12:34:56,romfile="]
    if system:
        args+=system_drive(system)
    if normal:
        args+=["-fw_cfg","name=opt/rboot/recovery,string=sys"]
    elif web:
        args += ["-fw_cfg","name=opt/rboot/recovery,string=web"]
    return args


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8088)
    parser.add_argument("--flash",type=Path,default=TARGET/"recovery.raw")
    parser.add_argument("--console",action="store_true")
    parser.add_argument("--system",type=Path,default=TARGET/"system.raw")
    parser.add_argument("--normal",action="store_true")
    args=parser.parse_args()
    print(f"http://127.0.0.1:{args.port}/",flush=True)
    raise SystemExit(sp.call(board(args.port,args.flash.resolve(),web=not args.console,system=args.system,normal=args.normal),cwd=ROOT))
