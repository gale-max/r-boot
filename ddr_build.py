"""Build the pre-DRAM library and the QEMU-only OCRAM stage."""
from pathlib import Path
import subprocess
import os
import zlib

OUT = Path("target/ddr")
BOARD = Path("bsp/imx8mp_evk/spl")
TARGET = "aarch64-unknown-none-softfloat"


def build(sim=None):
    OUT.mkdir(parents=True, exist_ok=True)
    rust = ["rustc", "--edition=2021", "--target", TARGET, "-Dwarnings",
            "-Copt-level=s", "-Cpanic=abort", "-Crelocation-model=static",
            "--remap-path-prefix", f"{Path.cwd()}=/rboot"]
    lib = OUT / "libddr.rlib"
    elf = OUT / ("qemu-ddr-sim.elf" if sim else "qemu-imx8mp.elf")
    image = elf.with_suffix(".bin")
    subprocess.run(rust + ["--crate-type=rlib", "--crate-name=ddr",
                           "src/spl/lib.rs", "-o", lib], check=True)
    payload = Path("target/rboot-imx8mp.bin").read_bytes()
    if not 28 <= len(payload) <= 0x1000000:
        raise ValueError("invalid rboot payload length")
    subprocess.run(["wsl", "-d", "ubuntu-jammy", "-e", "dtc", "-I", "dts", "-O", "dtb",
                    "-o", "target/ddr/early.dtb", "bsp/imx8mp_evk/monitor.dts"], check=True)
    manifest = OUT / "manifest.rs"
    manifest.write_text(f"const SIZE: usize = {len(payload)};\n"
                        f"const CRC: u32 = {zlib.crc32(payload)};\n")
    env = dict(os.environ, SPL_DTB=str((OUT/"early.dtb").resolve()), SPL_MANIFEST=str(manifest.resolve()))
    if sim:
        env["DDR_SIM_SOURCE"] = str(sim.resolve(strict=True))
        rust += ["--cfg", "ddr_sim"]
    subprocess.run(rust + [BOARD / "stage.rs", "--extern", f"ddr={lib}",
                           f"-Clink-arg=-T{BOARD}/stage.ld", "-o", elf], check=True,
                   env=env)
    subprocess.run(["llvm-objcopy", "-O", "binary", elf, image], check=True)
    if not 0 < image.stat().st_size <= 0x26000:
        raise ValueError("invalid ocram image size")
    return image


if __name__ == "__main__":
    print(build())
