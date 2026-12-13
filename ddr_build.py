"""Build the pre-DRAM library and the QEMU-only OCRAM stage."""
from pathlib import Path
import subprocess

OUT = Path("target/ddr")
BOARD = Path("bsp/imx8mp_evk/ddr")
TARGET = "aarch64-unknown-none-softfloat"


def build():
    OUT.mkdir(parents=True, exist_ok=True)
    rust = ["rustc", "--edition=2021", "--target", TARGET, "-Dwarnings",
            "-Copt-level=s", "-Cpanic=abort", "-Crelocation-model=static",
            "--remap-path-prefix", f"{Path.cwd()}=/rboot"]
    lib = OUT / "libddr.rlib"
    elf = OUT / "qemu-imx8mp.elf"
    image = elf.with_suffix(".bin")
    subprocess.run(rust + ["--crate-type=rlib", "--crate-name=ddr",
                           "src/ddr/mod.rs", "-o", lib], check=True)
    subprocess.run(rust + [BOARD / "stage.rs", "--extern", f"ddr={lib}",
                           f"-Clink-arg=-T{BOARD}/stage.ld", "-o", elf], check=True)
    subprocess.run(["llvm-objcopy", "-O", "binary", elf, image], check=True)
    if not 0 < image.stat().st_size <= 0x26000:
        raise ValueError("invalid ocram image size")
    return image


if __name__ == "__main__":
    print(build())
