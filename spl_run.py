"""Boot the i.MX8MP OCRAM stage interactively or run monitor commands."""
from pathlib import Path
import subprocess
import sys

from ddr_build import build
from run import machine


def board(stage=None, dtb="target/ddr/early.dtb", probe=False):
    args = ["qemu-system-aarch64", "-M", "imx8mp-evk", "-m", "1G",
            "-display", "none", "-monitor", "none", "-serial", "null"]

    def preload(path, address, entry=False):
        arg = f"loader,file={Path(path).as_posix()},addr={address:#x},force-raw=on"
        args.extend(["-device", arg + (",cpu-num=0" if entry else "")])

    preload(dtb, 0x40000000)
    preload("target/rboot-imx8mp.bin", 0x45000000 if stage else 0x40200000, not stage)
    if stage:
        preload(stage, 0x920000, True)
    if probe:
        preload("target/imx-probe.bin", 0x42000000)
    return args


if __name__ == "__main__":
    commands = sys.argv[1:]
    if commands[:1] == ["--prebuilt"]:
        commands = commands[1:]
        stage = Path("target/ddr/qemu-imx8mp.bin")
        for path in [stage, Path("target/ddr/early.dtb"), Path("target/rboot-imx8mp.bin")]:
            if not path.is_file():
                sys.exit(f"missing prebuilt file {path}")
    else:
        stage = build()
    args = board(stage)
    if not commands:
        sys.exit(subprocess.call(args + ["-serial", "stdio"]))
    with machine(args) as read:
        print(read(timeout=12), end="")
        for cmd in commands:
            print(read(cmd), end="")
