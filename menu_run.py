"""Interactive ramfb and USB keyboard with optional dedicated SPI media."""
import argparse
import subprocess
from pathlib import Path
from run import ROOT,TARGET
from disk_run import args

def board(el2=False):
    cmd=args("nvme",TARGET/"gpt-ext4.raw")
    cmd.remove("-nographic")
    if el2:
        cmd[cmd.index("-M")+1]="virt,virtualization=on,gic-version=3"
        cmd[cmd.index("-bios")+1]="target/rboot-el2.bin"
    return cmd+["-serial","stdio","-device","ramfb","-device","qemu-xhci,id=xhci","-device","usb-kbd,bus=xhci.0"]

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--el2",action="store_true")
    parser.add_argument("--spi",type=Path)
    options=parser.parse_args()
    cmd=board(options.el2)
    if options.spi:
        cmd+=["-drive",f"if=none,file={options.spi.resolve()},format=raw,id=flash,cache=writethrough","-device","virtio-blk-device,drive=flash"]
    raise SystemExit(subprocess.call(cmd,cwd=ROOT))
