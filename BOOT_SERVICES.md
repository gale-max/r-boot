# RBoot 启动与存储指南

## 直接运行

使用默认 qemu_virt_defconfig。将磁盘包解压到工程，确认 target 下有 mbr-fat32.raw 和 gpt-ext4.raw。Windows PowerShell 进入工程根目录，按需执行。

```powershell
python disk_run.py nvme gpt-ext4.raw
```

在串口先从分区装入 ARM64 Image 和 initramfs。地址和长度使用十六进制。使用 filesize 前先保存内核长度，因为后一次 load 会更新它。

```text
load nvme 0:1 42000000 /boot/Image
setenv kernel_size ${filesize}
load nvme 0:1 47000000 /boot/initrd
setenv bootargs console=ttyAMA0
bootefi 42000000 ${kernel_size} 47000000:${filesize}
```

内核应输出 EFI stub: Booting Linux Kernel，随后打印 Loaded initrd from LINUX_EFI_INITRD_MEDIA_GUID、efi ExitBootServices 和 RBOOT_USERSPACE_OK。该路径执行 PE 入口。裸 Image 入口使用 booti。

## GRUB 和 EFI

[加载器](src/efi.rs) 按 PE SizeOfImage 分配 2 MiB 对齐的内存。映像上限 128 MiB，实际容量还受可用连续内存限制。加载源、传入的 initrd、固件以及 LMB 保留区均排除在空闲页之外。可信应用与固件运行在同一 EL1。运行期间部分 EFI 分配区需要执行权限，应用返回时恢复禁止执行。使用 bootefi 前应核实镜像来源。A/B 镜像验签和 EFI Secure Boot 属于不同流程。

[服务表实现](src/efi/services.rs) 对照 [UEFI 2.11 Boot Services](https://uefi.org/specs/UEFI/2.11/07_Services_Boot_Services.html) 的顺序组织。保留字段为空。各组实测范围如下。

| 服务 | 实现与测试 |
|---|---|
| 页、池和内存图 | 分配、释放、描述符、MapKey，拒绝过期键 |
| 事件和时间 | TPL、轮询、定时器、通知、事件组、单调计数器、Stall |
| 设备及协议 | 安装、替换、卸载、通知、查找、打开记录、多协议操作和驱动绑定 |
| 映像 | PE32+ ARM64 应用、DIR64、内存形式的 LoadImage、StartImage、Exit、UnloadImage |
| 系统交接 | 配置表、DTB、LoadFile2 initrd、ExitBootServices、释放启动盘 DMA |
| 其他 | 控制台、CRC32、CopyMem、SetMem、i6300ESB 看门狗 |

从磁盘 bootflow 进入 EFI 时，GRUB 通过只读 EFI Block I/O 读取启动盘，自行解析分区和文件系统。[GRUB 生成脚本](grub_image.py) 使用 Debian 的 grub-common 与 grub-efi-arm64-bin 2.06-13+deb12u2。下载到 target/grub 后校验固定 SHA-256，在 WSL ubuntu-jammy 中解包，调用 grub-mkimage。生成测试镜像需要 target/Image 和 target/initrd。执行完整 Linux 回归可准备这两个文件。

```powershell
python grub_image.py
python test_services.py
python test_efi.py
python test_grub_disk.py
```

- chain.efi 内置 memdisk，GRUB 从里面载入 Image 和 initrd。test_efi.py 使用 QEMU loader 预置文件到 RAM，由 RBoot 执行 bootefi。
- disk.efi 内置配置和磁盘模块。test_grub_disk.py 将它复制到临时 USB FAT32 盘的 /EFI/BOOT/BOOTAA64.EFI。GRUB 从 (hd0,msdos1)/boot/Image 和 /boot/initrd 启动，Linux 命令行含 rboot.disk=1。QEMU 只使用 BIOS 和 USB 盘。
- 独立探针 [test_services.py](test_services.py) 通过 AArch64 调用约定检查服务返回值、协议与子镜像生命周期。按需启用 i6300ESB，测试地址为 00:05.0。

当前覆盖同步单核、轮询式启动。LoadImage 使用内存缓冲区，驱动绑定覆盖单级控制器，通用文件路径加载、递归连接、完整 TPL 调度、后台异步定时器和部分运行时接口仍待扩展。已实现的时间、变量、虚拟地址转换与 Linux 实测见[运行时指南](TRUST_RUNTIME.md)。完整标准一致性需要另行执行 UEFI SCT。当前服务表与启动测试的通过范围以这里列出的场景为准。

## USB Hub 与菜单

```text
usb rescan
usb tree
bootdev list
part list usb 0
part list usb 1
usb:1 info
setenv boot_targets usb0 usb1
setenv bootmeths efi extlinux
bootflow scan -l
bootmenu show 10
```

菜单计时单位为秒。上下键或 j、k 移动，数字 0 到 9 直达，回车启动，q 或 Ctrl+C 退出。首次按键停止倒计时。原有 bootmenu 和 bootmenu 1 仍分别列出和选择 bootcmd 候选项，使用从 1 开始的编号。

QEMU 适配范围是 xHCI 根端口和一层 Hub，BOT 存储，LUN 0。运行中插拔后执行 usb rescan，再扫描启动项。重扫为当前拓扑重新编号，写入前请核对分区与容量。[热插拔测试](test_hotplug.py) 使用 QMP device_add、device_del 在同一次运行中增加和移除第二块磁盘，分别覆盖直连与 Hub。设备变化由主动扫描处理。移除前先结束读写。

## PXE

使用 python run.py 提供的网络，默认 TFTP 根目录为 target。在 target/pxelinux.cfg/default 写入：

```text
DEFAULT virt
LABEL virt
 KERNEL /Image.gz
 INITRD /initrd
 APPEND console=ttyAMA0 rboot.pxe=ok
```

```text
dhcp
setenv serverip 10.0.2.2
pxe get
pxe list
pxe boot virt
```

显式文件可使用 pxe get 10.0.2.2:pxelinux.cfg/default。配置复用 extlinux 标签、参数与设备树语法，配置上限 32 KiB。支持 IPv4 DHCP 获取地址、固定服务器或 serverip、TFTP 获取配置与文件、LMB 放置 initrd。DHCP 引导选项、按 UUID/MAC/IP 搜索和 PXE ROM 链式加载留待扩展。测试脚本 test_pxe.py 验证内核收到 rboot.pxe=ok 和菜单救援项启动。

## SPI 和命名分区

[驱动](src/drivers/spi/mod.rs) 将总线事务与芯片命令分开。sf probe 和 nand probe 按启动树的 spi-gpio、PL061、低有效片选 0 和 1 探测，使用模式 0。NOR 目标 JEDEC ef4017，8 MiB，256 字节页、4 KiB 擦除块。NAND 目标 efaa21，128 MiB，2048 字节数据页加 64 字节 OOB，128 KiB 擦除块。NAND 写入按整页对齐，检查坏块首个 OOB 字节和芯片状态，坏块操作返回错误。

默认 QEMU virt 使用命令级仿真测试 SPI。sandbox 每次创建一片新的易失介质，每片最多 256 个 2 KiB 已写入页。以下示例仅操作仿真介质。使用 python run.py，先通过 test.py 准备 target/pattern.bin。

```text
sf sandbox
nand sandbox
mtd list
setenv mtdparts 'nor0:64K(rom)ro,128K(params),-(other);nand0:1M(kernel),-(rootfs)'
mtd part
tftp 48000000 pattern.bin
mtd perase params 0 1000
mtd pwrite params 48000000 0 800
mtd pread params 49000000 0 800
crc32 49000000 800
nand bad 20000
```

mtd part 接受设备名和以逗号分隔的分区，大小采用十进制字节、0x 前缀、K 或 M，@ 指定偏移，- 表示余下空间。mtd part clear 清空配置。用 saveenv 持久化定义。pread、pwrite 的参数为分区名、RAM 地址、分区内偏移和长度。perase 省去 RAM 地址。ro 限制命名分区接口，原始芯片命令按物理地址操作。独立的 CFI 固件升级保护始终生效。

cfi1 映射第二个 64 MiB pflash 的前 60 MiB，尾部 4 MiB 保留给环境、升级和 EFI 变量。test_mtd.py 使用一次性文件重启验证定义与写入结果，并检查相邻内容。物理 SPI 时序、写保护位配置、ECC 注错、掉电恢复和坏块迁移需要板级验证。nand markbad 会写入 OOB 标记，测试覆盖 sandbox 和一次性持久化镜像。持久化介质 见[新版指南](TRUST_RUNTIME.md)。
