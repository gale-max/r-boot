# RBoot 运行与调试手册

## 从磁盘启动 Linux

测试盘路径为 target/gpt-ext4.raw、target/mbr-fat32.raw。进入工程目录后任选一条命令即可验证。仅使用发行包时，先按[磁盘启动说明](DISK_BOOT.md)生成测试盘。

```powershell
python disk_run.py nvme gpt-ext4.raw "diskboot nvme 0:1"
python disk_run.py scsi gpt-ext4.raw "diskboot scsi 0:1"
python disk_run.py mmc mbr-fat32.raw "diskboot mmc 0:1"
```

三条路径均使用 QEMU -nic none，读取盘上的 /boot/Image 与 /boot/initrd，执行到 RBOOT_USERSPACE_OK。下文的 run.py 使用原有裸盘测试环境，保留驱动与网络验证流程。

## 快速运行

本机验证环境为 Windows、Rust 1.95.0、LLVM clang、llvm-ar、llvm-objcopy、Python 3.13 和 QEMU 10.2.0。PowerShell 进入工程目录后执行以下命令。发行包已含 target/rboot.bin，可直接运行最后一条。

```powershell
python -m pip install kconfiglib==14.1.0
python configure.py qemu_virt_defconfig
rustup target add aarch64-unknown-none-softfloat
.\build.ps1
python run.py
```

串口提示符是 `=>`。地址和长度参数使用十六进制，输出中的块数和字节数使用十进制。以下命令可在同一次启动中执行。

```text
help
mmu
mmu translate 42000000
meminfo
memtest
dm tree
dm uclass
pci
flinfo
mtd list
phy
mdio read 1 2
nvme info
scsi info
mmc info
md 40000000 40
nvme read 42000000 1 1
md 42000000 20
scsi read 42000000 1 1
mmc read 42000000 1 1
i2c read 50 0 80 42000000
mii read 1 2
dhcp
tftp 42000000 rboot.bin
reset
```

批量运行示例为 `python run.py pci "nvme read 42000000 1" "md 42000000 10"`。脚本通过本机回环串口逐条等待提示符，完成后关闭该 QEMU 实例。

## 设备模型与回归验证

[DM 设计、设备命令、扩展方法和验证记录](DM.md) 包含实例编号和板级适配说明。执行 `dm uclass` 可查看块设备序号，默认机型的 `blk:2 read 42000000 1` 与 `nvme:0 read 42000000 1` 指向同一控制器。

准备好 target/Image 后，PowerShell 运行 `.\verify.ps1 -Linux` 可执行构建、格式检查、Clippy、主机 FDT 单测、不同拓扑及 Linux 回归。主机测试使用 Windows GNU Rust 和 GCC 链接器。发行包首次使用时先运行 `python kernel.py` 获取测试内核。完整回归还会执行 test_disk.py，两块测试盘缺失时会调用 WSL2 重建。省略 `-Linux` 运行基础回归。

分项运行命令如下。

```powershell
python test.py
python kernel.py
python test.py --linux
```

第一条命令验证复位、PCI、PHY、EDID、I²C NACK、DHCP、TFTP、HTTP、三块磁盘、Flash 和地址边界。每种磁盘写入 32 个扇区，再读到独立内存区域，与 Python 生成的 16 KiB 数据计算 CRC32 比较。run.py 为三个 64 MiB 测试盘启用 snapshot，写入在退出时丢弃。盘上 LBA 1 保存各自的测试标记。Flash 使用 QEMU 临时存储，第二组可擦写，第一组保留给固件。

第二条命令从 [Alpine 3.22 ARM64 netboot](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/aarch64/netboot/) 获取 vmlinuz-virt，核对本次测试记录的 SHA-256 并提取 Image。上游更新后可自行提供 target/Image，跳过提取步骤。本机已有这两个文件。发行包省略 Linux 镜像和工具链缓存。

第三条命令额外编译 init.rs，生成 newc 格式 initramfs。测试用回环 HTTP 服务将 34,734,080 字节的内核传到 0x42000000，TFTP 将 initrd 传到 0x48000000，再执行 `booti 42000000 48000000:650`。脚本按实际 initrd 长度生成末尾参数。本次 Linux 6.12.115-0-virt 执行 /init 并打印 RBOOT_USERSPACE_OK。该 PID 1 只验证用户态入口，打印后等待信号。

## 软件结构

| 模块 | 职责 |
|---|---|
| bsp/qemu_virt/ | 从 Flash 复制至 0x40200000，清零 BSS，设置栈顶 0x40800000 |
| src/hw.rs | MMIO、计时器、PL011 控制台 |
| src/main.rs | 串口解析、RAM 范围检查、md、crc32 |
| src/fdt.rs、src/dm/、src/drivers/pci.rs | 设备树解析、绑定、探测、PCI ECAM 和 BAR 分配、VirtIO 发现 |
| src/arch/、src/memory/ | ARM64 页表、缓存维护、LMB、动态堆、Slab 和 DMA 分配 |
| src/drivers/block.rs、nvme.rs、scsi.rs、virtio_scsi.rs、mmc.rs、sdhci.rs | 统一扇区传输接口，NVMe 队列、VirtIO-SCSI READ/WRITE(10)、SDHCI eMMC PIO |
| src/drivers/mtd.rs、cfi.rs、i2c.rs | CFI 并行 NOR、Radeon DDC 引脚模拟 I²C 时序 |
| src/drivers/eth.rs、mdio.rs、phy.rs、src/net.rs | e1000 DMA 描述符、MDIO、smoltcp、DHCP、TFTP 和 HTTP |
| src/fs/ | 分区、FAT32、ext4、extlinux 配置及启动项扫描 |
| src/system.rs、src/drivers/virtio_blk.rs、linux/ | Linux 版本清单、分区写入、启动看门狗、用户态确认 |
| src/env.rs、persist.rs | 启动策略和冗余 Flash 记录 |
| src/image.rs、update.rs、recovery.rs | 镜像校验、槽位切换和 HTTP 恢复 |
| src/boot.rs | 检查 ARM64 Image 头和放置范围，复制 FDT、补充 /chosen 属性并跳转 |

板级配置默认为单核 Cortex-A57、256 MiB RAM、highmem=off。原始 FDT 位于 0x40000000，设备从 0x41000000 起的非缓存池动态分配 DMA 页，普通页池位于 0x41400000，FDT 副本位于 0x41800000。加载上限来自设备树，默认用户加载范围为 [0x42000000, 0x50000000)。采用单线程轮询，固件开启 MMU、I-Cache 和 D-Cache，在进入 Linux 前完成缓存清理和状态切换。

## 驱动范围与命令

- `mmu` 查询实际开关和映射属性，`mmu translate 地址` 查询单个地址。`meminfo` 显示页池占用，`memtest` 测试分配器，`cache flush 42000000 1000` 清理并失效指定加载区缓存行。
- `nvme info`、`mmc info`、`scsi info` 和 `blk:0 info` 查询扇区数。`phy` 读取 ID 与链路状态，`mdio read 1 2` 读取 Clause 22 寄存器。`mtd list` 显示 bank、擦除单元及写入权限。`mtd read|write RAM地址 Flash地址 长度` 和 `mtd erase Flash地址` 沿用原有 Flash 参数顺序。

- PCIe 支持根总线多功能设备及多个同类实例。按 BAR 实际大小从设备树的 MEM32 窗口分配空间。
- `nvme|scsi|mmc read|write addr lba [count]` 使用 512 字节扇区。NVMe 使用 NSID 1，VirtIO-SCSI 使用现代 MMIO 传输、target 0、LUN 0，eMMC 使用 SDHCI PCI 用户区。可按裸 LBA 读写，或按文件路径加载和写入。
- `flash read|write addr offset bytes` 使用整片地址。用户写区为 0x04000000 至 0x07bfffff，地址和长度按 4 字节对齐。`erase 4000000` 擦除第二组首个 256 KiB 扇区。
- `i2c read 50 0 80 42000000` 读取 ati-vga 自带的 EDID。支持单字节偏移和连续读。`mii read 1 2` 使用 e1000 MDIC。独立 SoC I²C 主控和其他 PHY 需要相应驱动。
- 默认 IPv4 为 10.0.2.15/24，网关 10.0.2.2。dhcp 更新当前会话地址和网关。`tftp 42000000 10.0.2.2:Image` 使用 512 字节数据块。`http 42000000 http://10.0.2.2:8000/Image` 使用 IPv4 和 Content-Length，主机可执行 `python -m http.server 8000 --bind 127.0.0.1 --directory target`。当前使用明文传输，适合受控测试环境。
- `booti 42000000 [48000000:长度]` 支持未压缩 ARM64 Image 和可选 initramfs，沿用 QEMU 提供的设备树。`bootm` 支持 gzip 和内联 FIT。`bootcmd` 支持按序回退。

验证范围为上述 QEMU 配置。物理板卡还需要独立的时钟、复位、引脚、DDR 初始化、缓存一致性与 DMA 验证。
