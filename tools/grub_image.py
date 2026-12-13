"""Build a standalone ARM64 GRUB test image without installing packages on the host."""
from host import LINUX
import hashlib,subprocess,tarfile,urllib.request
from run import ROOT,TARGET
packages={
    "grub-common_2.06-13+deb12u2_amd64.deb":"fa2a91e48bb85effb1d9e22e16d83774e6de0ae6167268e8150e76ae963ec671",
    "grub-efi-arm64-bin_2.06-13+deb12u2_arm64.deb":"04e469e0221a357bfe0a1f0fc558f08a92edf99ef13c321aa9ea1e04951a2914",
}
work=TARGET/"grub"
work.mkdir(exist_ok=True)
def linux(*args):
    subprocess.run(LINUX + list(args),cwd=work,check=True,timeout=240)
for name,digest in packages.items():
    file=work/name
    if not file.exists():
        with urllib.request.urlopen("https://deb.debian.org/debian/pool/main/g/grub2/"+name,timeout=90) as response:
            data=response.read()
        if hashlib.sha256(data).hexdigest()!=digest:raise ValueError(name)
        file.write_bytes(data)
    if hashlib.sha256(file.read_bytes()).hexdigest()!=digest:raise ValueError(name)
    if not (work/"usr"/("bin/grub-mkimage" if "common" in name else "lib/grub/arm64-efi/linux.mod")).exists():
        linux("dpkg-deb","-x",name,".")
(work/"chain.cfg").write_bytes(b"""echo RBOOT_GRUB_OK
linux (memdisk)/Image console=ttyAMA0 nokaslr rboot.grub=1
initrd (memdisk)/initrd
boot
""")
with tarfile.open(work/"payload.tar","w",format=tarfile.USTAR_FORMAT) as tar:
    for name in ["Image","initrd"]:
        tar.add(TARGET/name,arcname=name)
linux("usr/bin/grub-mkimage","-O","arm64-efi","-d","usr/lib/grub/arm64-efi","-p","/boot/grub",
    "-m","payload.tar","-c","chain.cfg","-o","../chain.efi","echo","normal","linux","tar","memdisk","boot")
print("GRUB standalone", (TARGET/"chain.efi").stat().st_size)

(work/"disk.cfg").write_bytes(b"""echo RBOOT_GRUB_DISK
ls
linux (hd0,msdos1)/boot/Image console=ttyAMA0 nokaslr rboot.disk=1
initrd (hd0,msdos1)/boot/initrd
boot
""")
linux("usr/bin/grub-mkimage","-O","arm64-efi","-d","usr/lib/grub/arm64-efi","-p","/boot/grub",
    "-c","disk.cfg","-o","../disk.efi","echo","normal","linux","part_msdos","part_gpt","fat","ext2","boot","ls")
