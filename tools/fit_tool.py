"""Build inline ARM64 FITs. Signing is a separate, host-only operation."""
import argparse
import gzip
import hashlib
from pathlib import Path
import struct
import os

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / "firmware.pub"
KEY = Path(os.environ.get("RBOOT_SIGN_KEY", ROOT.parent / "rboot-local-keys" / "dev-ed25519.pem"))
DOMAIN = b"RBOOT-FIT-V1\0"


def keys(new=False):
    from cryptography.hazmat.primitives import serialization as ser
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    if new:
        if KEY.exists():
            raise SystemExit("Key exists. Choose another RBOOT_SIGN_KEY for a new trust root.")
        KEY.parent.mkdir(parents=True, exist_ok=True)
        key = Ed25519PrivateKey.generate()
        with KEY.open("xb") as f:
            f.write(key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.PKCS8, ser.NoEncryption()))
        PUBLIC.write_bytes(key.public_key().public_bytes_raw())
    else:
        key = ser.load_pem_private_key(KEY.read_bytes(), password=None)
        if key.public_key().public_bytes_raw() != PUBLIC.read_bytes():
            raise ValueError("Wrong signing key")
    return key


def u32(n):
    return struct.pack(">I", n)


def z(s):
    return s.encode()+b"\0"


def pad(b):
    return b+bytes(-len(b)%4)


def build(payload, version=None, ramdisk=None, compressed=True, rootfs=None, linux=False, spl_dtb=None, bl31=None, external=None):
    if external is not None and (spl_dtb is None or external not in ("offset", "position")):
        raise ValueError("external layout requires SPL offset or position")
    tail = bytearray()
    positions = []
    if bl31 is not None and (spl_dtb is None or not 4 <= len(bl31) <= 0x20000):
        raise ValueError("BL31 requires an SPL FIT and must fit 128 KiB")
    if spl_dtb is not None and (version is None or compressed or ramdisk is not None or rootfs is not None or linux):
        raise ValueError("SPL needs version, uncompressed firmware and DTB")
    fw = version is not None
    kind = "firmware" if fw and rootfs is None and not linux else "kernel"
    names, tree = bytearray(), bytearray()

    def begin(s):
        tree.extend(u32(1)+pad(z(s)))

    def end():
        tree.extend(u32(2))

    def prop(k, v):
        if isinstance(v, str):
            v = z(v)
        tree.extend(u32(3)+u32(len(v))+u32(len(names)))
        names.extend(z(k))
        offset = 56+len(tree)
        tree.extend(pad(v))
        return offset

    def image(name, data, compression):
        begin(name)
        prop("description", name)
        prop("type", {"fdt": "flat_dt", "atf": "firmware"}.get(name, name))
        prop("arch", "arm64")
        if bl31 is not None:
            address = {"firmware": 0x40200000, "fdt": 0x40000000, "atf": 0x970000}[name]
            prop("load", u32(address))
            if name != "fdt":
                prop("entry", u32(address))
        if name == "atf":
            prop("os", "arm-trusted-firmware")
        elif name != "fdt":
            prop("os", "u-boot" if kind == "firmware" else "linux")
        prop("compression", compression)
        if external:
            positions.append((prop("data-"+external, u32(len(tail))),len(tail)))
            prop("data-size", u32(len(data)))
            tail.extend(pad(data))
        else:
            prop("data", data)
        begin("hash-1")
        prop("algo", "sha256")
        prop("value", hashlib.sha256(data).digest())
        end()
        end()

    begin("")
    prop("description", "RBoot i.MX8MP SPL" if spl_dtb is not None else "RBoot virt " + kind)
    prop("#address-cells", u32(1))
    prop("timestamp", u32(0))
    if fw:
        if not 0 < version < 2**32:
            raise ValueError("version must be 1..4294967295")
        prop("compatible", "rboot,imx8mp-evk-spl" if spl_dtb is not None else "rboot,qemu-virt-arm64")
        prop("rboot,version", u32(version))
        sigpos = prop("rboot,ed25519", bytes(64))
    begin("images")
    image(kind, gzip.compress(payload, mtime=0) if compressed else payload,
          "gzip" if compressed else "none")
    if spl_dtb is not None:
        image("fdt", spl_dtb, "none")
    if bl31 is not None:
        image("atf", bl31, "none")
    if ramdisk is not None:
        image("ramdisk", ramdisk, "none")
    if rootfs is not None:
        image("filesystem", rootfs, "none")
    end()
    begin("configurations")
    prop("default", "conf-1")
    begin("conf-1")
    prop("description", "i.MX8MP EVK" if spl_dtb is not None else "QEMU virt")
    if spl_dtb is not None:
        prop("fdt", "fdt")
    if bl31 is None:
        prop(kind, kind)
    else:
        prop("firmware", "atf")
        prop("loadables", "firmware")
    if rootfs is not None:
        prop("filesystem", "filesystem")
    if ramdisk is not None:
        prop("ramdisk", "ramdisk")
    end()
    end()
    end()
    tree.extend(u32(9))
    size = 56+len(tree)+len(names)
    blob = bytearray(struct.pack(">10I", 0xd00dfeed, size, 56, 56+len(tree), 40,
                                 17, 16, 0, len(names), len(tree))+bytes(16)+tree+names)
    if external:
        blob = bytearray(pad(blob))
        blob[4:8] = u32(len(blob))
        if external == "position":
            for at,offset in positions:
                blob[at:at+4] = u32(len(blob)+offset)
    if fw:
        blob[sigpos:sigpos+64] = keys().sign(hashlib.sha256(DOMAIN+blob).digest())
    return blob + tail


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["keygen", "firmware", "linux","signed-linux","efi"])
    parser.add_argument("--version", type=int)
    parser.add_argument("--input", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--initrd", type=Path)
    options = parser.parse_args()
    if options.mode == "keygen":
        keys(True)
        print("Public key written. Rebuild the factory BIOS before signing updates.")
    else:
        fw = options.mode == "firmware"
        if (fw or options.mode=="signed-linux") and not options.version:
            parser.error("--version required")
        if options.mode=="signed-linux" and not options.initrd:
            parser.error("signed-linux requires --initrd")
        src = options.input or ROOT/"target"/("rboot.bin" if fw else "Image")
        data = src.read_bytes()
        if options.mode=="efi":
            if not data.startswith(b"MZ") or not options.out:parser.error("specify --input PE and --out")
            options.out.write_bytes(data+b"RBOOTPE1"+keys().sign(hashlib.sha256(b"RBOOT-PE-V1\0"+data).digest()))
            raise SystemExit(0)
        if fw and data[4:12] != b"RBOOT64!":
            parser.error("expected RBoot ARM64 firmware")
        out = options.out or ROOT/"target"/(f"firmware-{options.version}.itb" if fw else "linux.itb")
        out.write_bytes(build(data, options.version if fw or options.mode=="signed-linux" else None,
                              options.initrd.read_bytes() if options.initrd else None,linux=options.mode=="signed-linux"))
        print(out, out.stat().st_size)
