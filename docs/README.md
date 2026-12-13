# RBoot 文档

[返回项目首页](../README.md)

从工程根目录运行文档中的命令。首次启动建议先在 QEMU virt 检查串口和设备树，再按目标板选择启动介质。涉及写入和升级时，请先核对镜像布局，保留可用副本。

## 构建与使用

| 要完成的任务 | 阅读指南 |
|---|---|
| 构建第一个 ARM64 镜像、查看设备与命令 | [快速上手](guides/QUICKSTART.md) |
| 选择 Kconfig、USB 主机和 EFI 配置 | [平台配置](guides/PLATFORM.md) |
| 使用命令行、Hush、FDT、Overlay 和文件写入 | [串口与脚本](guides/MONITOR.md) |

## 启动路径

| 启动场景 | 阅读指南 |
|---|---|
| 从 GPT、MBR、FAT32 或 ext4 加载 Linux | [磁盘启动](boot/DISK_BOOT.md) |
| 扫描启动项、选择启动方法和失败回退 | [Bootflow](boot/BOOTFLOW.md) |
| 使用 GRUB、EFI、USB Hub、网络 PXE 和 MTD | [启动服务](boot/BOOT_SERVICES.md) |
| i.MX8MP SPL 从 SD 双副本直接加载 RBoot | [SD 启动](boot/SD_SPL.md) |
| SD、eMMC、SPI NOR 多介质与 TF-A 交接 | [多介质 SPL](boot/SPL_MEDIA.md) |

## 升级与安全

| 关注点 | 阅读指南 |
|---|---|
| 固件 HTTP 升级、版本选择与恢复 | [Recovery](update/RECOVERY.md) |
| Linux 内核、rootfs 联动升级和启动确认 | [Linux A/B](update/SYSTEM_AB.md) |
| mkimage、配置签名、NOR 双镜像与看门狗 | [RSA FIT 与 NOR](security/FIT_NOR.md) |
| EFI 证书注册、认证变量与板级接入 | [UEFI 与 i.MX8MP](security/UEFI_IMX.md) |
| EFI Runtime Services、图形菜单与 SPI 更新 | [运行时与信任策略](security/TRUST_RUNTIME.md) |

## 架构与移植

| 子系统 | 阅读指南 |
|---|---|
| 设备树匹配、早期探测、设备绑定和驱动扩展 | [设备模型](architecture/DM.md) |
| 堆、Slab、LMB、缓存与 DMA | [内存管理](architecture/MEMORY.md) |
| OCRAM、DDR 控制器、PHY 训练与板级验收 | [DDR 初始化](architecture/DDR.md) |