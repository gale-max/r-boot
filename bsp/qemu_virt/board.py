"""QEMU virt default device population and scratch media."""

def command(target):
    args = [
        "qemu-system-aarch64", "-M", "virt,highmem=off", "-cpu", "cortex-a57",
        "-m", "256M", "-bios", "target/rboot.bin", "-nographic", "-monitor", "none",
        "-global", "virtio-mmio.force-legacy=false",
        "-device", "ati-vga,model=rv100,romfile=",
        "-device", "virtio-scsi-device,id=h", "-device", "sdhci-pci,id=sd",
        "-netdev", "user,id=u,tftp=target",
        "-device", "e1000,netdev=u,mac=52:54:00:12:34:56,romfile=",
    ]
    for name, dev in [("nvme", "nvme,serial=RB01"),
                      ("scsi", "scsi-hd,bus=h.0,scsi-id=0,lun=0"), ("mmc", "emmc")]:
        path = target / f"{name}.raw"
        if not path.exists():
            with path.open("xb") as f:
                f.truncate(64 << 20)
                f.seek(512)
                f.write((name + "-RBOOT").encode())
        args += ["-drive", f"if=none,file=target/{name}.raw,format=raw,id=d{name},snapshot=on",
                 "-device", dev + ",drive=d" + name]
    return args
