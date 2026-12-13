# 从磁盘启动 ARM64 Linux

## 直接运行

本机工程的 target 下已有两块 128 MiB 测试盘。PowerShell 进入工程目录执行以下命令。脚本通过 -bios 启动 RBoot，只挂一块盘，使用 QEMU 的 -nic none 和临时写快照。

```powershell
python disk_run.py nvme gpt-ext4.raw "diskboot nvme 0:1"
python disk_run.py scsi gpt-ext4.raw "diskboot scsi 0:1"
python disk_run.py mmc mbr-fat32.raw "diskboot mmc 0:1"
```

前两条命令分别通过 NVMe 和 VirtIO-SCSI 访问同一份 GPT/ext4 镜像。第三条命令通过 SDHCI 访问 MBR/FAT32 镜像。运行时加载 /boot/Image 与 /boot/initrd，Linux 执行 initramfs 中的 Rust PID 1，输出 RBOOT_USERSPACE_OK。脚本识别到该标记后退出。验证终点是用户态入口，磁盘上的文件系统用于提供启动文件。

需要交互时执行 `python disk_run.py nvme gpt-ext4.raw`，在 RBoot 提示符输入以下命令。

```text
part list nvme 0
fstype nvme 0:1
ls nvme 0:1 /boot
size nvme 0:1 /boot/Image
load nvme 0:1 46000000 /boot/pattern.bin
crc32 46000000 4104
lmb list
diskboot nvme 0:1
```

## 文件系统接口

命令语义参考 [U-Boot load](https://docs.u-boot.org/en/latest/usage/cmd/load.html)。接口名可选 nvme、mmc、scsi 或 blk。设备从 0 编号，分区从 1 编号，未给分区号时选择 1，0:0 访问整盘文件系统。数字参数采用十六进制。路径使用绝对路径。

| 命令 | 用途 |
|---|---|
| part list mmc 0 | 列出分区号、起始 LBA、扇区数和名称或类型 |
| fstype scsi 0:1 | 检测并打开文件系统 |
| ls mmc 0:1 /boot | 列目录，显示十进制字节数 |
| size nvme 0:1 /boot/Image | 返回十六进制文件长度 |
| load mmc 0:1 42000000 /boot/Image | 直接读取到指定 RAM 区域 |
| fatls、fatload、ext4ls、ext4load | 使用与 ls、load 相同的参数，并检查目标格式 |
| diskboot nvme 0:1 /boot/Image /boot/initrd | 自动选择加载区并进入内核 |
| diskboot nvme 0:1 /boot/Image - | 只加载 Image，沿用原始 FDT |

src/fs/partition.rs 校验 GPT 头部及分区项数组的 CRC32。主表读取失败时尝试最后一个扇区的备份头及对应表项，成功时显示 GPT backup。支持 MBR 主分区、扩展分区及向前链接的 EBR，逻辑分区号从 5 开始。分区对象将相对字节偏移转换为磁盘 LBA，读取前检查分区边界。

src/fs/mod.rs 定义只读 FileSystem 接口。src/fs/fat.rs 解码 FAT32 BPB、活动 FAT、目录项、8.3 短名和 UTF-16 长名，按簇链读取数据。src/fs/ext.rs 将分区读取接口适配到 [ext4-view 1.0.0](https://docs.rs/ext4-view/1.0.0/ext4_view/)，直接向目标内存填充文件内容。内核镜像无需在堆中保留副本。文件读取结束后关闭块设备会话并释放 DMA 区域。

当前范围为 512 字节逻辑扇区、32 位 LBA 。文件写入由 [src/fs/write.rs](src/fs/write.rs) 在分区范围内暂存和提交，使用方法见[写入手册](MONITOR.md)。GPT 上限为 1024 项，表项为 128、256 或 512 字节。FAT32 使用 512 字节文件系统扇区。串口支持可打印 ASCII 输入。ls、size 和 load 支持常规带空格的文件名，diskboot 的两个路径参数使用无空格路径。磁盘内容应来自可信来源，分区表 CRC 校验用于检测损坏。当前流程加载未压缩 ARM64 Image 和可选 initramfs。

## 内存选择与设备树

diskboot 先读取 64 字节 Image 头，检查魔数、text_offset 和 image_size。按文件长度与运行时镜像尺寸中的较大值规划空间。内核基址以 2 MiB 对齐，从低地址开始搜索。initramfs 按 4 KiB 对齐，优先使用镜像之后的高端空闲区。LMB 保留项、地址范围和镜像重叠检查在交接前完成。

src/memory/lmb.rs 参考 [U-Boot LMB](https://docs.u-boot.org/en/latest/develop/lmb.html) 管理固件、设备树和命令预留区。表容量 96 项。启动时读取 FDT 头指定的内存保留表和 /reserved-memory 的有效子节点。先处理固定 reg，再处理 size、alignment 和 alloc-ranges。no-map 区域向外对齐到 4 KiB，在三级页表中留空，交接前的缓存清理跳过这些页。低端 32 MiB 为 BSP 固定保留区，若设备树请求与其冲突，固件报告错误并停止初始化。

```text
lmb list
lmb reserve 46000000 100000
lmb free 46000000
lmb alloc 200000 200000
```

alloc 从高端寻找指定长度与对齐的连续空间，返回值为本次预留的起始地址。free 仅接受手工预留项的起始地址。预留区会阻止后续加载操作覆盖该区域。命令预留和按 size 选择的动态地址作用于固件阶段。Linux 接收原有设备树的保留声明，并自行决定动态区位置。单独使用 load 时由调用者选择文件间互不覆盖的地址。

## 重建与验证

```powershell
.\build.ps1
python kernel.py
python disk_images.py
python test_disk.py
.\verify.ps1 -Linux
```

kernel.py 校验已记录的 Alpine ARM64 内核摘要。已有未压缩 target/Image 时可以跳过该步骤。disk_images.py 调用 WSL2 的 ubuntu-jammy，使用 sgdisk、sfdisk、mkfs.ext4、e2fsck、mkfs.fat、fsck.fat 和 mtools。mcopy 缺失时脚本通过 apt-get download 将 mtools 解包至 target/tools。生成过程只操作工程 target 下的测试文件，更新同名镜像。两块测试盘各包含一个 96 MiB 分区，起始 LBA 为 2048。

新版测试盘包含 /boot/Image.gz、/boot/linux.itb 和 [extlinux 启动配置](BOOTFLOW.md)，首次从旧版本迁移时执行 `python disk_images.py` 重新生成测试盘。已有两块新版盘时，verify.ps1 -Linux 复用现有测试镜像。更换内核或 init.rs 后使用 `.\verify.ps1 -Linux -RebuildDisks`。单独执行 `python test_disk.py --quick` 验证分区、文件、内存和 CRC，跳过三次内核启动。
