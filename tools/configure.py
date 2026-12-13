"""Kconfiglib front end. Run from the project root."""
import sys, os
from pathlib import Path
import kconfiglib

k=kconfiglib.Kconfig()
action=sys.argv[1] if len(sys.argv)>1 else "olddefconfig"
src=Path(os.environ.get("RBOOT_CONFIG",".config"))
if action.endswith("_defconfig"):
    src=Path("configs")/action
elif not src.exists() and 'RBOOT_CONFIG' not in os.environ:
    src=Path("configs/qemu_virt_defconfig")
k.load_config(str(src))
if action=="guiconfig":
    from guiconfig import menuconfig
    menuconfig(k)
elif action=="menuconfig":
    from menuconfig import menuconfig
    menuconfig(k)
elif action=="savedefconfig":
    k.write_min_config("defconfig")
elif action=="emit":
    for s in k.unique_defined_syms:
        print(s.name+"="+s.str_value)
elif action=="olddefconfig" or action.endswith("_defconfig"):
    print(k.write_config(".config"))
else:
    raise SystemExit("expected *_defconfig, olddefconfig, savedefconfig or menuconfig")
