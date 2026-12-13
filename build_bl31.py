"""Build TF-A v2.12.0 for the QEMU i.MX8MP model only."""
from pathlib import Path
from hashlib import sha256
import tarfile
import urllib.request
import tempfile
import shutil
import subprocess

URL = "https://codeload.github.com/TrustedFirmware-A/trusted-firmware-a/tar.gz/refs/tags/v2.12.0"
SHA = "d95aaf292792c98035910d7e6c64ebfb297c897fef510415db1612f6d39f9223"
OUT = Path("target/ddr")


def notices(tree):
    # Retain copyright and license headers for the files used by this platform.
    paths = set()
    for dep in (tree / "build/imx8mp/release").rglob("*.d"):
        for name in dep.read_text().split():
            if name.endswith((".c", ".S", ".h")) and (tree / name).is_file():
                paths.add(name)
    headers = set()
    for name in sorted(paths):
        src = (tree / name).read_text(encoding="utf8",errors="replace").lstrip()
        while src.startswith("/*") and "*/" in src:
            h,src=src.split("*/",1)
            if "copyright" in h.lower() or "redistribution" in h.lower():
                headers.add(h+"*/")
            src=src.lstrip()
    if not headers:
        raise ValueError("no TF-A source notices found")
    license_text=(tree / "docs/license.rst").read_text(encoding="utf8")
    (OUT / "TF-A-license.rst").write_text(license_text+"\n\n"+"\n\n".join(sorted(headers)),encoding="utf8")


def build():
    OUT.mkdir(parents=True, exist_ok=True)
    archive = Path("target/ddr-ref/tfa.tar.gz")
    archive.parent.mkdir(exist_ok=True)
    if not archive.exists():
        urllib.request.urlretrieve(URL, archive)
    if sha256(archive.read_bytes()).hexdigest() != SHA:
        raise ValueError("unexpected TF-A source archive")
    with tempfile.TemporaryDirectory(dir=OUT) as temp:
        with tarfile.open(archive) as source:
            source.extractall(temp, filter="data")
        tree = Path(temp) / "trusted-firmware-a-2.12.0"
        gpc = tree / "plat/imx/imx8m/imx8mp/gpc.c"
        text = gpc.read_text(encoding="utf8")
        for domain in ("HSIOMIX", "USB1_PHY", "USB2_PHY"):
            call = f"imx_gpc_pm_domain_enable({domain}, true);"
            if text.count(call) != 1:
                raise ValueError("unexpected GPC source")
            text = text.replace(call, "/* QEMU has no GPC USB handshake. */")
        gpc.write_bytes(text.encode())
        # Force consumption of the SPL parameters instead of a default BL33 PC.
        subprocess.run(["wsl", "-d", "ubuntu-jammy", "-e", "make", "-C", tree.resolve().relative_to(Path.cwd()).as_posix(),
                        "-j8", "PLAT=imx8mp", "CROSS_COMPILE=aarch64-linux-gnu-",
                        "BUILD_STRING=qemu-rboot", "PRELOADED_BL33_BASE=0", "bl31"],
                       stdout=subprocess.DEVNULL, check=True)
        shutil.copyfile(tree / "build/imx8mp/release/bl31.bin", OUT / "bl31.bin")
        notices(tree)


if __name__ == "__main__":
    build()
