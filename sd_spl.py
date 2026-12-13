"""Build the i.MX8MP QEMU SD SPL and a read-only two-copy SD image."""
from pathlib import Path
import os
import subprocess
import sys

from ddr_build import BOARD, OUT, TARGET
from fit_tool import build
from run import machine

STAGE = OUT / "sd-spl.bin"
DISK = OUT / "spl-sd.raw"
DTB = OUT / "sd.dtb"
SLOTS = (1 << 20, 4 << 20)
LIMIT = 2 << 20


def compile_stage(dts=BOARD / "sd.dts", dtb=DTB, stage=STAGE, features="sd"):
    OUT.mkdir(exist_ok=True, parents=True)
    if dts is not None:
        subprocess.run(["wsl", "-d", "ubuntu-jammy", "-e", "dtc", "-I", "dts", "-O", "dtb",
                    "-o", dtb.as_posix(), dts.as_posix()], check=True)
    env = dict(os.environ, SPL_DTB=str(dtb.resolve()), CARGO_HOME=str(Path(".cargo-cache").resolve()))
    env["CARGO_ENCODED_RUSTFLAGS"] = f"--remap-path-prefix={Path.cwd()}=/rboot"
    subprocess.run(["cargo", "rustc", "--locked", "--manifest-path", BOARD / "Cargo.toml",
                    "--target", TARGET, "--target-dir", OUT / "sd-build", "--release",
                    "--features", features, "--bin", "rboot-sd-spl", "--", f"-Clink-arg=-T{(BOARD / 'stage.ld').resolve()}"],
                   env=env, check=True)
    elf = OUT / "sd-build" / TARGET / "release" / "rboot-sd-spl"
    subprocess.run(["llvm-objcopy", "-O", "binary", elf, stage], check=True)
    if not 0 < stage.stat().st_size <= 0x26000:
        raise ValueError("SPL outside OCRAM budget")


def bundle(version, dtb=None):
    return build(Path("target/rboot-imx8mp.bin").read_bytes(), version,
                 compressed=False, spl_dtb=DTB.read_bytes() if dtb is None else dtb)


def write_image(path, primary, backup):
    if max(len(primary), len(backup)) > LIMIT:
        raise ValueError("oversized SD slot")
    with path.open("wb") as f:
        f.truncate(8 << 20)
        for offset, data in zip(SLOTS, (primary, backup)):
            f.seek(offset)
            f.write(data)


def prepare():
    compile_stage()
    write_image(DISK, bundle(2), bundle(1))


def board(disk=DISK):
    args = ["qemu-system-aarch64", "-M", "imx8mp-evk", "-m", "1G",
            "-display", "none", "-monitor", "none", "-serial", "null",
            "-device", f"loader,file={STAGE.as_posix()},addr=0x920000,force-raw=on,cpu-num=0"]
    if disk is not None:
        args += ["-drive", f"if=sd,index=0,file={disk.as_posix()},format=raw,snapshot=on"]
    return args


if __name__ == "__main__":
    commands = sys.argv[1:]
    if commands[:1] == ["--prebuilt"]:
        commands = commands[1:]
    else:
        prepare()
    if not DISK.is_file() or not STAGE.is_file():
        sys.exit("missing SD image or OCRAM stage")
    if not commands:
        sys.exit(subprocess.call(board() + ["-serial", "stdio"]))
    with machine(board()) as read:
        banner = read(marker=b"spl recovery required",timeout=20)
        print(banner, end="")
        if "spl recovery required" in banner:
            sys.exit(1)
        for command in commands:
            print(read(command, timeout=10), end="")
