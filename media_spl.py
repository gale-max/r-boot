"""Build and boot signed, three-image FITs through QEMU i.MX8MP storage."""
import argparse
from pathlib import Path
import subprocess
import sys

from fit_tool import build
from run import machine
from sd_spl import board, compile_stage, DTB, OUT, LIMIT, STAGE, write_image

BL31 = OUT / "bl31.bin"
SD = OUT / "atf-sd.raw"
EMMC = OUT / "atf-emmc.raw"
NOR = OUT / "atf-nor.raw"


def bundle(version, external=None):
    return build(Path("target/rboot-imx8mp.bin").read_bytes(), version,
                 compressed=False, spl_dtb=DTB.read_bytes(), bl31=BL31.read_bytes(), external=external)


def write_emmc(path, boot0, boot1):
    if max(len(boot0), len(boot1)) > LIMIT:
        raise ValueError("oversized eMMC boot partition")
    # QEMU raw eMMC layout: Boot0, Boot1, no RPMB, then an 8 MiB user area.
    with path.open("wb") as f:
        f.truncate(2 * LIMIT + (8 << 20))
        f.write(boot0)
        f.seek(LIMIT)
        f.write(boot1)


def prepare():
    if not BL31.exists():
        from build_bl31 import build as build_atf
        build_atf()
    compile_stage()
    primary, secondary = bundle(2), bundle(1)
    write_image(SD, primary, secondary)
    write_emmc(EMMC, primary, secondary)
    write_image(NOR, bundle(2, "offset"), bundle(1, "position"))


def devices(sd=None, emmc=None, boot=0, nor=None):
    args = board(sd)
    if emmc is not None:
        if boot not in (0, 1):
            raise ValueError("eMMC boot partition")
        args += ["-drive", f"if=none,id=mmc,file={emmc.as_posix()},format=raw,snapshot=on",
                 "-device", f"emmc,bus=sd-bus,drive=mmc,boot-partition-size={LIMIT},boot-config={(boot+1)<<3}"]
    if nor is not None:
        chip = {8 << 20: "w25q64", 32 << 20: "w25q256"}.get(nor.stat().st_size)
        if chip is None:
            raise ValueError("NOR image must be 8 or 32 MiB")
        args += ["-drive", f"if=none,id=nor,file={nor.as_posix()},format=raw,snapshot=on",
                 "-device", f"{chip},bus=spi,drive=nor"]
    return args


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prebuilt", action="store_true")
    parser.add_argument("medium", choices=["sd", "boot0", "boot1", "nor"])
    parser.add_argument("commands", nargs="*")
    opt = parser.parse_args()
    if not opt.prebuilt:
        prepare()
    opts = {"sd": dict(sd=SD), "boot0": dict(emmc=EMMC),
            "boot1": dict(emmc=EMMC, boot=1), "nor": dict(nor=NOR)}[opt.medium]
    if not STAGE.exists() or not all(p.is_file() for p in opts.values() if isinstance(p, Path)):
        sys.exit("missing SPL or medium")
    args = devices(**opts)
    if not opt.commands:
        sys.exit(subprocess.call(args + ["-serial", "stdio"]))
    with machine(args) as read:
        banner = read(marker=b"recovery required",timeout=20)
        print(banner,end="")
        if "RBoot NXP" not in banner or "BL31:" not in banner:
            sys.exit(1)
        for cmd in opt.commands:
            print(read(cmd,timeout=10),end="")
