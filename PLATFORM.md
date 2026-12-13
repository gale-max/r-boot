# ARM64 virt 配置、脚本和可移动介质启动

## 配置固件

在工程根目录使用 PowerShell。构建依赖 Python、Kconfiglib、Rust 裸机目标以及 LLVM 的 clang、llvm-ar、llvm-objcopy。EFI 测试还需要 lld-link。发行包附带默认、安全、精简、EL2 和 i.MX8MP 五份固件。参见[配置与验证](TRUST_RUNTIME.md)。

```powershell
python -m pip install kconfiglib==14.1.0
python configure.py qemu_virt_defconfig
./build.ps1
python run.py
```

[Kconfig](Kconfig) 定义选项与依赖，[configure.py](configure.py) 解析配置，[build.rs](build.rs) 向 Rust 编译器传递选项。默认选择 configs/qemu_virt_defconfig。工作目录有 .config 时优先使用它。RBOOT_CONFIG 环境变量可临时指定另一份配置文件。

| 操作 | 命令 |
|---|---|
| Windows 图形配置，需要 Tk | python configure.py guiconfig |
| 终端菜单，需要 curses | python configure.py menuconfig |
| 用默认值补齐新选项 | python configure.py olddefconfig |
| 导出相对默认值的差异 | python configure.py savedefconfig |
| 打印依赖求值结果 | python configure.py emit |
| 切换到精简配置 | python configure.py minimal_defconfig |

切换配置后执行 ./build.ps1。精简配置保留 extlinux、基本命令和 4 条历史，关闭 Hush 控制语法、光标编辑、USB 和 EFI。USB_STORAGE 依赖 USB，BOOTMETH_EFILOADER 依赖 EFI_LOADER。HISTORY_SIZE 可设 1 至 32。完整回归使用 qemu_virt_defconfig。

## 交互与脚本

左右键、Ctrl+B/F 移动光标，Home/End 或 Ctrl+A/E 跳到行首或行尾。支持中间插入、退格、Delete、Ctrl+D 删除当前字符、Ctrl+K 删除至行尾、Ctrl+W 删除前一个词。上下键切换历史，Tab 补全，Ctrl+U 清行，Ctrl+C 取消当前输入。

```text
setenv devices 'usb0 nvme0 mmc0'
for dev in $devices; do if bootflow scan $dev; then bootflow list; else echo missing $dev; fi; done
setenv probe 'if test -z "$slot"; then echo no-slot; elif [ "$slot" = A ]; then echo primary; else echo alternate; fi'
setenv slot A
run probe
false && echo skipped || echo fallback
```

[脚本模块](src/hush.rs) 参考 [U-Boot 命令解析](https://docs.u-boot.org/en/latest/usage/cmdline.html)。支持 if/elif/else/fi、for/in、while、until、do/done、test、[ ]、true、false、!、&&、|| 和两种变量引用。字符串可比相等和不等，整数比较使用 -eq、-ne、-lt、-le、-gt、-ge。控制块可在一条交互命令中输入，跨行脚本用 source。循环变量存入环境。普通分号序列沿用项目遇错停止规则，预期失败使用条件或 || 处理。控制块嵌套最多 12 层，单次执行共享 256 条命令预算。命令参数按空白切分，包含空格的复杂引用、管道、重定向和命令替换超出本版语法范围。

## USB 主机与磁盘

```powershell
python disk_run.py usb mbr-fat32.raw
```

```text
usb start
usb storage
part list usb 0
load usb 0:1 48000000 /boot/pattern.bin
save usb 0:1 48000000 /boot/copy.bin ${filesize}
setenv boot_targets usb0
bootflow scan -lb
```

[驱动](src/drivers/usb.rs) 轮询 xHCI 事件环，按端口和路由号寻址，支持同一控制器下多个直连盘及一级 USB Hub。当前为 Bulk-Only SCSI、LUN 0、512 字节扇区。拔插完成后执行 usb rescan，再执行 bootflow scan -l。序号随拓扑变化重新分配。示例及边界见[启动与存储指南](BOOT_SERVICES.md)。

## ARM64 EFI 应用

```powershell
python run.py "tftp 48000000 BOOTAA64.EFI" "bootefi 48000000 c00"
```

随包探针为 3072 字节，c00 是它的十六进制长度。TFTP、HTTP 和磁盘 load 都会更新 fileaddr、filesize。将自备可信程序放到 /EFI/BOOT/BOOTAA64.EFI 后可以执行以下命令。

```text
setenv boot_targets usb0
setenv bootmeths efi extlinux
bootmeth list
bootflow scan -l
bootflow select efi
bootflow boot
load usb 0:1 48000000 /EFI/BOOT/BOOTAA64.EFI
bootefi 48000000
```

[加载器](src/efi.rs) 校验 ARM64 PE32+ EFI_APPLICATION，按实际映像大小分配空间、复制节、清零尾部并处理 DIR64 重定位。系统表、协议、事件、子镜像与内存图由 [Boot Services](src/efi/services.rs) 提供。GRUB 与 Linux EFI Stub 复现步骤见[启动与存储指南](BOOT_SERVICES.md)。应用与固件同在 EL1，通用 bootefi 入口仅运行可信程序。

## 复现验证

```powershell
python configure.py qemu_virt_defconfig
./verify.ps1 -Linux -Upgrade -System -Browser
```

单独运行 python test_platform.py 可在临时 FAT32 副本上编译并安装探针，验证串口按键、脚本、USB、EFI 与 Linux 用户态。原始测试盘保持不变。python test_write.py usb 单独验证 USB 文件写入。完整回归还需要 WSL ubuntu-jammy 的磁盘工具、dtc、浏览器测试环境和本地签名开发密钥，详见 [MONITOR.md](MONITOR.md) 和 [RECOVERY.md](RECOVERY.md)。
