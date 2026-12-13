# r-boot

RBoot 是面向 ARM64 的 Rust 裸机引导程序，采用 U-Boot 风格的设备模型、命令行和启动流程。文件系统范围为 **FAT32 和 ext4**。固件使用 `no_std`，设备树修改通过 libfdt 实现。

**当前定位：QEMU 可运行的引导程序原型，适合功能开发和板级移植。** 在 QEMU virt 上已验证 Linux 用户态启动、GRUB、EFI Stub、网络启动及 A/B 升级回退。NXP i.MX 8M Plus EVK 已在 QEMU 上验证 OCRAM 前级、已有内存自检、二阶段入口和 ARM64 交接探针。首要量产门槛是让真实目标板从冷上电经过受信启动链，用板载 eMMC 启动 Linux 并完成健康确认。

## 快速开始

在工程根目录使用 PowerShell。验证环境包含 Rust 1.95.0、LLVM 的 clang、llvm-ar 和 llvm-objcopy、Python 3.13、QEMU 10.2.0。构建时 Cargo 缓存放在工程的 .cargo-cache，生成物位于 target。

```powershell
python -m pip install kconfiglib==14.1.0
rustup target add aarch64-unknown-none-softfloat
python configure.py qemu_virt_defconfig
./build.ps1
python run.py
```

出现 `=>` 后输入 `help`、`mmu`、`dm tree`、`pci` 或 `secureboot status`。默认开发配置允许未签名启动，首次证书注册应在隔离环境完成。脚本化串口检查可以执行 `python run.py "mmu" "dm tree"`。

### 从磁盘进入 Linux

按[磁盘指南](DISK_BOOT.md)准备 WSL2 ubuntu-jammy、磁盘工具及测试内核。已有测试盘时可直接执行最后两行。预期串口输出 `RBOOT_USERSPACE_OK`。

```powershell
python kernel.py
python disk_images.py
python disk_run.py nvme gpt-ext4.raw "bootflow scan -lb"
python disk_run.py mmc mbr-fat32.raw "diskboot mmc 0:1"
```

运行 `python menu_run.py` 后在串口输入 `bootmenu show 30`，用 USB 键盘选择启动项。运行 `python recovery.py` 后打开[本机升级页](http://127.0.0.1:8088/)。升级包、专用介质和签名材料的准备步骤见[固件恢复](RECOVERY.md)及[系统 A/B](SYSTEM_AB.md)。

## 固件与验证范围

`./profiles.ps1 all` 在 target 下生成五份固件。固件大小为本次构建的裸二进制长度，不包含 Linux、根文件系统、DTB 和磁盘镜像。

| 文件 | 字节 | 用途与验证边界 |
|---|---:|---|
| rboot.bin | 992,768 | virt EL1，默认开发及磁盘、网络、EFI 启动 |
| rboot-secure.bin | 991,952 | virt EL1，项目签名策略及安全升级 |
| rboot-minimal.bin | 573,520 | 精简配置，关闭 USB、EFI、Hush 控制结构及行编辑 |
| rboot-el2.bin | 992,848 | virt EL2/GICv3，切换至 EL1 后启动 Linux |
| rboot-imx8mp.bin | 585,776 | i.MX8MP EVK 二阶段，UART2、设备树、MMU、脚本和交接探针 |

默认版和安全版的区别见[运行时指南](TRUST_RUNTIME.md)。注册 PK 后，EFI 镜像使用 Authenticode 与 db/dbx 策略。未注册 PK 时，安全配置保留 RBoot 自定义 Ed25519 路径。原生 Linux FIT 与固件升级使用项目签名格式。实际部署应分别验证这两条信任链。

### SPL 多介质启动

[多介质指南](SPL_MEDIA.md)覆盖 i.MX8MP EVK 的 SD、eMMC Boot0、Boot1 和 SPI NOR。解压预构建包后执行 `python media_spl.py --prebuilt boot1 "boottrace show"`，可将 boot1 换为 sd、boot0 或 nor。QEMU 将 SPL 装入 OCRAM，SPL 按早期设备树指定的顺序从控制器读取签名 FIT，经 TF-A BL31 进入 RBoot。直接从 SD 交接的入口为 `python sd_spl.py --prebuilt "boottrace show"`，详见[SD 启动指南](SD_SPL.md)。

NOR 测试镜像包含 data-offset 和 data-position 两种外置数据 FIT。virt 的 NOR 增量更新命令为 `sf update` 和 `mtd pupdate`，用法见[运行时指南](TRUST_RUNTIME.md#nor-增量更新)。

### mkimage 签名和 NOR 升级

[签名和恢复指南](FIT_NOR.md)介绍 RSA-2048/4096 配置签名、SFDP 探测、四字节寻址、双镜像写入和 WDOG1 自动回退。预构建包执行 `python nor_lab.py update` 验证从 SD 更新到 NOR，执行 `python nor_lab.py rollback` 观察未确认时的自动复位与回退。命令使用临时模拟盘。

### DDR 初始化框架

[DDR 接入与验证](DDR.md)介绍独立的 Rust 前级库、板级寄存器表、PHY 固件装载与训练握手、降频恢复、内存检测及 SPL 镜像搬运。执行 `./profiles.ps1 imx8mp` 后运行 `python test_ddr.py`，可验证主机模拟控制器和 QEMU OCRAM 前级。QEMU 从暂存区搬运并校验二阶段镜像。实板总线、寄存器表和训练固件由具体 BSP 接入。

### 查看 SPL 启动记录

```powershell
./profiles.ps1 imx8mp
python spl_run.py "boottrace early" "ddr info" "boottrace show" "clk list"
```

已包含二进制的发布包可执行 `python spl_run.py --prebuilt "ddr info" "boottrace show"`，使用包内匹配的前级、DTB 和主程序。省略串口命令可以进入交互模式。前级内嵌早期设备树，按依赖顺序发现 RAM、时钟和串口。二阶段通过 OCRAM 记录显示检测范围、搬运校验值和分段耗时。当前 QEMU 运行在预置内存上，训练次数为零。独立故障模拟镜像由 `python test_ddr.py` 构建和运行，覆盖超时与降频。详见 [SPL 和 DDR](DDR.md)。

## 源码导航

| 目录 | 职责 | 常用入口 |
|---|---|---|
| [src/dm](src/dm) | 设备树匹配、依赖排序、设备绑定和资源发现 | [早期设备模型](src/dm/early.rs)、[RAM 节点规则](src/dm/ram.rs) |
| [src/drivers/ram](src/drivers/ram) | DDR 启动、训练、降频重试和内存检测 | [控制器接口](src/drivers/ram/mod.rs)、[PHY](src/drivers/ram/phy.rs) |
| [src/drivers/spi](src/drivers/spi) | SPI 控制器、NOR/NAND 操作及仿真后端 | [ECSPI](src/drivers/spi/imx_ecspi.rs)、[SPL NOR](src/drivers/spi/nor.rs)、[运行时命令](src/drivers/spi/mod.rs) |
| [src/drivers/mmc](src/drivers/mmc) | 卡枚举、分区切换和传输 | [USDHC](src/drivers/mmc/imx_usdhc.rs)、[SDHCI](src/drivers/mmc/sdhci.rs) |
| [src/spl](src/spl) | 启动流程、FIT 解析、镜像搬运、交接及试启动策略 | [库入口](src/spl/lib.rs)、[镜像加载](src/spl/loader.rs)、[NOR 策略](src/spl/nor_boot.rs) |
| [bsp/imx8mp_evk/spl](bsp/imx8mp_evk/spl) | 入口汇编、链接布局、控制器选择、板级接线和看门狗 | [板级入口](bsp/imx8mp_evk/spl/stage.rs)、[试启动接口](bsp/imx8mp_evk/spl/trial.rs) |
| [tests/ram](tests/ram) | 主机测试与 ARM64 故障模拟 | [测试入口](test_ddr.py) |

移植新板时，先在 BSP 中选择启动设备和内存窗口。增加控制器时，将寄存器操作放入对应驱动子目录，设备发现规则集中到 DM，介质选择与升级策略放入 SPL。详细流程见 [DM](DM.md) 和 [DDR](DDR.md)。

## 代码规模

统计来自 `python code_stats.py`，使用 Git 跟踪文件的工作区内容和 cloc 2.00。代码行扣除空行和注释，同内容文件按路径分别计算。按所在目录分类，vendor/libfdt 包含少量裸机适配代码。测试脚本内嵌的 EFI C 探针随脚本统计。配置、文档、Cargo 外部依赖、密钥和生成物另计。

| 范围 | 文件数 | 有效代码行 |
|---|---:|---:|
| 固件 Rust，src 与 bsp | 81 | 14,716 |
| BSP 汇编、链接脚本、DTS 与 Web 页面 | 7 | 260 |
| Linux 启动与健康检查脚本 | 2 | 50 |
| 构建、镜像和运行工具 | 27 | 1,440 |
| 回归脚本和探针 | 38 | 3,120 |
| **项目代码小计** | **155** | **19,586** |
| 随库 libfdt 与 C 适配层 | 17 | 3,079 |
| **合计** | **172** | **22,665** |

固件 Rust 中 EFI 为 2,310 行，驱动为 3,656 行，文件系统为 1,668 行，内存管理为 624 行，设备模型为 757 行。脚本会输出全部模块的明细。代码行仅反映维护规模，量产进度按下列验收项评估。

## 距离产品级 U-Boot 的差距

以一款采用 i.MX8MP、eMMC、以太网和 A/B 更新的 ARM64 产品为评估目标。P0 是建议在交付前关闭的风险，P1 取决于产品启用的接口。验收条件是后续工作建议，表中已有证据与验收目标分列。

| 优先级 | 领域 | 当前证据和主要差距 | 建议验收条件 |
|---|---|---|---|
| P0 | 冷启动与 BSP | QEMU 支持 OCRAM 前级自检、多介质 FIT 经模拟器专用 TF-A 启动和直接加载二阶段。冷启动框架通过主机模拟，实板需接入供电、时钟、DDRC 与 PHY 训练 | 接通 Boot ROM、SPL、DDR 固件、TF-A BL31 与 RBoot，生成可烧录镜像。在目标板冷启动、热复位、看门狗复位后均进入 Linux 用户态 |
| P0 | 板载设备 | virt 验证 PCI SDHCI、NVMe、VirtIO 和 e1000。i.MX8MP 模型验证 UART2 和前级 USDHC1、USDHC3 启动。ECSPI3 通过 QTest 片选桥验证 NOR 读写和双镜像恢复 | 实现板级时钟、复位、pinctrl、供电、USDHC、以太网和 PHY。实测 eMMC 读写、总线模式、链路恢复、DMA 一致性与异常超时 |
| P0 | 启动信任链 | 已测 PK、KEK、db、dbx、短证书链、签名 FIT 和防重放。变量与版本记录依赖可改写介质 | 由 SoC 硬件信任根认证前级和主固件，保护变量、版本水位和调试控制台，验证密钥轮换、旧介质快照与恢复入口的策略 |
| P0 | 升级及断电恢复 | QEMU 验证 HTTP 升级、A/B 回退、看门狗和用户态确认。管理面使用明文 HTTP | 建立设备身份及管理授权。实板在擦除、写入、切换、确认期间分段断电，核对旧槽、可恢复入口和回滚记录 |
| P0 | 存储可靠性 | FAT32/ext4 已做写后 CRC 和外部文件系统检查。单次写入上限 512 KiB，ext4 要求干净卸载和 4 KiB 块 | 固定出厂分区与文件系统特性。用实际 eMMC 验证缓存刷写、坏介质、写满和断电一致性。关键更新走独立 A/B 槽 |
| P1 | EFI 与标准启动 | 已启动特定 GRUB、Linux EFI Stub。安全变量在退出 Boot Services 前更新，普通非易失变量支持运行期写入 | 按目标 OS 执行 UEFI SCT、证书链、异常镜像、启动项与运行时兼容测试，补齐产品依赖的协议 |
| P1 | 驱动模型与扩展 | 设备表上限 128 项，采用单核轮询。USB 键盘和存储已覆盖直连与一级 Hub | 按目标设备清单扩展资源管理、总线地址翻译和桥接，并验证多控制器、热插拔与错误恢复 |
| P0 | 发布质量 | 工程提供脚本和 QEMU 回归。物理板自动化、量产烧录、长期维护和许可清单待建立 | 固化工具链、依赖、物料清单和可复现构建，接入实板 CI，保存固件哈希、板号、测试报告及恢复操作规程 |

建议先保留已验证的厂商前级和 TF-A，将 RBoot 作为 BL33 接入。第一阶段只验收串口、实际 DTB、板载 eMMC、Linux 启动和健康确认。第二阶段再推进硬件验签、受保护存储和断电回归。该顺序可把 DDR 初始化问题与主引导程序问题分开定位。

对照资料包括上游 [i.MX8MP EVK 构建流程](https://docs.u-boot.org/en/latest/board/nxp/imx8mp_evk.html)、[xPL 与 BL31 交接](https://docs.u-boot.org/en/latest/develop/spl.html)、[Verified Boot](https://docs.u-boot.org/en/latest/usage/fit/verified-boot.html)、[Standard Boot](https://docs.u-boot.org/en/latest/develop/bootstd/overview.html)、[UEFI](https://docs.u-boot.org/en/latest/develop/uefi/uefi.html) 和 [pytest 回归](https://docs.u-boot.org/en/latest/develop/pytest/usage.html)。

## 回归与维护

```powershell
./verify.ps1
./verify.ps1 -Linux
./verify.ps1 -Linux -Upgrade -System -Browser -Profiles
python code_stats.py
```

基础回归包括格式、Clippy、FDT 单测、DM 和设备检查。完整回归需要 WSL2（含 dtc、fdtput、mkimage、openssl）、Linux 镜像、LLVM、Pillow、Chrome、Playwright、cryptography 和匹配 firmware.pub 的开发签名密钥。Git 保存公钥和 Cargo.lock，私钥、构建缓存、磁盘及发行固件由运行环境单独管理。独立执行 `python test_auth.py` 使用一次性证书。依赖 memchr 2.8.4 和 sha2 0.11.3 在当前 Rust 上有未来兼容性提示，升级工具链前需复查。

| 主题 | 文档 |
|---|---|
| 调试命令、内存布局与驱动 | [运行手册](QUICKSTART.md) · [内存管理](MEMORY.md) · [设备模型](DM.md) |
| Kconfig、命令、FDT、脚本 | [平台配置](PLATFORM.md) · [串口与文件写入](MONITOR.md) |
| 启动策略与磁盘 | [Bootflow](BOOTFLOW.md) · [GPT、MBR、FAT32、ext4](DISK_BOOT.md) |
| EFI、USB、PXE、SPI | [启动服务](BOOT_SERVICES.md) · [运行时](TRUST_RUNTIME.md) · [UEFI 与 i.MX8MP](UEFI_IMX.md) |
| 升级和健康确认 | [固件恢复](RECOVERY.md) · [Linux 系统 A/B](SYSTEM_AB.md) |

## 许可证

RBoot 自有代码采用 [MIT 许可证](LICENSE)。第三方组件保留各自的版权和许可声明，包括 [libfdt](vendor/libfdt/BSD-2-Clause)。TF-A 的构建及许可文件见[多介质启动指南](SPL_MEDIA.md)。
