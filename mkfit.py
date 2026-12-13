"""Build a standard signed configuration with WSL mkimage and embed its control DTB."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from sd_spl import BOARD, OUT, compile_stage, write_image

W = ["wsl", "-d", "ubuntu-jammy", "-e"]
LOCAL = Path("target/fit-tools/usr/bin/mkimage")


def build(bits=2048, keydir=None, version=2, next_image=False):
    if not 2 <= version < 2**32:
        raise ValueError("FIT version must be in 2..4294967295")
    if not (OUT/"bl31.bin").exists():
        from build_bl31 import build as build_atf
        build_atf()
    if bits not in (2048, 4096):
        raise ValueError("RSA key size")
    OUT.mkdir(exist_ok=True, parents=True)
    prefix = OUT / f"rsa{bits}"
    control = prefix.with_suffix(".dtb")
    stage = prefix.with_suffix(".bin")
    disk = prefix.with_suffix(".raw")
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        work = Path(tmp).resolve().relative_to(Path.cwd())
        def run(*args):
            subprocess.run(W + [str(a) for a in args], check=True, stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE if args[0]=="openssl" else None)
        run("dtc", "-I", "dts", "-O", "dtb", "-p", "4096", "-o", control.as_posix(),
            (BOARD/"sd.dts").as_posix())
        shutil.copyfile(control,work/"board.dtb")
        if keydir is None:
            keydir = work.as_posix()
            run("openssl","req","-new","-x509","-nodes","-newkey",f"rsa:{bits}","-subj","/CN=RBoot test/",
                "-keyout",keydir+"/dev.key","-out",keydir+"/dev.crt","-days","1","-batch")
        tool = os.getenv("MKIMAGE",LOCAL.as_posix() if LOCAL.exists() else "mkimage")
        def image(name,file,kind,address,system):
            osprop = f'os = "{system}"; entry = <{address}>;' if system else ""
            return f'''{name} {{
                description = "{name}";
                data = /incbin/("{file}");
                type = "{kind}"; arch = "arm64"; compression = "none";
                load = <{address}>; {osprop}
                hash-1 {{ algo = "sha256"; }};
            }};'''
        images = image("atf","../bl31.bin","firmware","0x970000","arm-trusted-firmware")
        images += image("uboot","../../rboot-imx8mp.bin","firmware","0x40200000","u-boot")
        images += image("board","board.dtb","flat_dt","0x40000000",None)
        def sign(version, external):
            its = work/"boot.its"
            its.write_text(f'''/dts-v1/;
/ {{
    description = "RBoot i.MX8MP";
    #address-cells = <1>;
    compatible = "rboot,imx8mp-evk-spl";
    rboot,version = <{version}>;
    images {{ {images} }};
    configurations {{
        default = "conf-1";
        conf-1 {{
            description = "TF-A with RBoot";
            firmware = "atf"; loadables = "uboot"; fdt = "board";
            signature-1 {{
                algo = "sha256,rsa{bits}";
                key-name-hint = "dev";
                sign-images = "firmware", "loadables", "fdt";
            }};
        }};
    }};
}};''')
            out = prefix.with_suffix(f".{version}.itb")
            run(tool, "-f", its.as_posix(), "-k", keydir, "-K", control.as_posix(), "-r",
                *(["-E"] if external else []), out.as_posix())
            return out.read_bytes()
        write_image(disk, sign(version,False), sign(version-1,True))
        if next_image:
            sign(version+1,True)
    compile_stage(None,control,stage,"fit-rsa")
    return stage,disk


def prepare_managed(*, qtest=False):
    # NOR first, so an inserted SD update card cannot bypass the journal.
    control = OUT/"nor-control.dtb"
    control.write_bytes((OUT/"rsa2048.dtb").read_bytes())
    subprocess.run(["wsl","-d","ubuntu-jammy","-e","fdtput","-t","s",control.as_posix(),
                    "/chosen","u-boot,spl-boot-order","/spi@30840000"],check=True)
    if qtest:
        compile_stage(None,control,OUT/"cs.bin","fit-rsa,qtest-cs")
    compile_stage(None,control,OUT/"nor-spl.bin","fit-rsa,nor-managed")


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bits", type=int, default=2048)
    parser.add_argument("--keys", help="WSL path containing dev.key and dev.crt")
    parser.add_argument("--managed",action="store_true",help="also build the RSA2048 managed NOR profile")
    parser.add_argument("--version",type=int,default=2)
    opt = parser.parse_args()
    if opt.managed and opt.bits != 2048:
        parser.error("the NOR lab uses the RSA2048 control tree")
    build(opt.bits,keydir=opt.keys,version=opt.version)
    if opt.managed:
        prepare_managed()
