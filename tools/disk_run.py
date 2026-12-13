"""Boot using a partitioned disk, with no network backend or QEMU -kernel."""
from run import command, machine, ROOT, TARGET
import subprocess
import sys


def args(kind, image):
    base = command(TARGET)
    base = base[:base.index("-device")] + ["-nic", "none"]
    dev = {"usb":["-device","qemu-xhci,id=xhci","-device","usb-storage,bus=xhci.0,drive=boot"],
           "nvme": ["-device", "nvme,drive=boot,serial=BOOT"],
           "scsi": ["-device", "virtio-scsi-device,id=h", "-device",
                    "scsi-hd,bus=h.0,scsi-id=0,lun=0,drive=boot"],
           "mmc": ["-device", "sdhci-pci,id=sd", "-device", "emmc,drive=boot"]}[kind]
    return base + ["-drive", f"if=none,id=boot,format=raw,file={image},snapshot=on"] + dev


if __name__ == "__main__":
    kind = sys.argv[1] if len(sys.argv)>1 else "nvme"
    image = TARGET / (sys.argv[2] if len(sys.argv)>2 else "gpt-ext4.raw")
    if not image.exists():
        sys.exit("Run python tools/disk_images.py first")
    board = args(kind, image)
    import os
    if "RBOOT_FLASH" in os.environ:
        from recovery import flash_drive
        board += flash_drive(os.environ["RBOOT_FLASH"])
    if len(sys.argv) <= 3:
        sys.exit(subprocess.call(board, cwd=ROOT))
    with machine(board) as run:
        print(run(), end="")
        for cmd in sys.argv[3:]:
            print(run(cmd, b"RBOOT_USERSPACE_OK"), end="")
