# ARM64 安全启动、EFI 运行时和持久化介质

在项目根目录打开 PowerShell。工具链与基础测试盘准备见 [README](README.md) 和 [平台指南](PLATFORM.md)。

## 选择配置

`./profiles.ps1 all` 按配置编译五份固件，保留用户的 .config。常规 `./build.ps1` 继续读取本地配置。

| target 下的固件 | QEMU 入口 | 用途 |
|---|---|---|
| rboot.bin | virt EL1 | 默认开发环境，支持原有 Image、gzip、FIT 和 EFI |
| rboot-minimal.bin | virt EL1 | 精简配置，关闭 USB、EFI、Hush 控制结构和行编辑 |
| rboot-secure.bin | virt EL1 | 强制执行下述 RBoot 签名策略 |
| rboot-el2.bin | virt,virtualization=on,gic-version=3 | 在 EL2 设置计时器访问与 HCR，降到 EL1，使用 SMC PSCI |
| rboot-imx8mp.bin | NXP i.MX 8M Plus EVK | UART2 和 ARM64 二阶段入口，详见[板级指南](UEFI_IMX.md) |

两个 virt BSP 共用 virt 的 RAM 布局、启动汇编和设备树发现。默认入口通过 HVC 调用 PSCI。切换 BSP 可设置 RBOOT_BSP=qemu_virt_el2。移植其他 SoC 还需要适配启动入口、链接布局、串口、RTC、复位方法和 DMA 地址。EL2 配置和安全配置分别构建。

## 验证启动链

安装 QEMU 后执行 `python secure_run.py`。脚本预装包内签名样本，检查 secureboot status，执行已签名的 PE 程序，然后解包 FIT 并等待 Linux PID 1 输出 RBOOT_USERSPACE_OK。验证样本只需编译进 BIOS 的公钥。

签名工具使用 RBOOT_SIGN_KEY 指向的 Ed25519 私钥，公钥须与 firmware.pub 匹配。重新生成密钥会改变项目公钥，已有签名需按新信任根重新发行。以下命令用于已有匹配私钥的开发环境。

```powershell
python fit_tool.py signed-linux --input target/Image --initrd target/initrd --version 9 --out target/secure-linux.itb
python fit_tool.py efi --input target/BOOTAA64.EFI --out target/signed.efi
python fit_tool.py firmware --input target/rboot-secure.bin --version 4 --out target/secure-fw.itb
```

签名 FIT 对签名字段清零后的整棵树计算带域标识的 SHA-256 并验签，核对机型、版本、内核和 ramdisk。安全版拒绝裸启动、外部启动参数、替换的设备树和独立 initrd。PE 镜像使用 RBOOTPE1 尾部签名，LoadImage 也执行检查。安全版 HTTP 固件升级额外检查候选固件的策略标记。A/B 升级版本水位与显式回滚沿用[升级机制](SYSTEM_AB.md)，手工 bootm 验签只检查正版本号。

上述 Ed25519 签名样本用于未注册 PK 的 RBoot 安全配置。注册 PK 后，EFI 应用执行标准 Authenticode 和 db/dbx 检查。配置和限制见[UEFI 证书管理](UEFI_IMX.md)。网络升级使用 HTTP，部署时需隔离管理网络。

## EFI Runtime Services

[运行时实现](src/efi/runtime.rs) 使用固定驻留区和单核串行调用。接口顺序参照 [UEFI Runtime Services](https://uefi.org/specs/UEFI/2.11/08_Services_Runtime_Services.html)。时钟从 PL031 初始化，之后使用计数器，设置只影响本次运行。支持 GetTime、SetTime、GetVariable、GetNextVariableName、SetVariable、QueryVariableInfo、GetNextHighMonotonicCount、ResetSystem、SetVirtualAddressMap 和 ConvertPointer。

变量有 16 个槽，其中 3 个为只读状态项、4 个用于安全数据库、9 个用于普通变量。每项最多 4096 字节，名称上限 63 个 UTF-16 单元。属性 6 对应易失变量，属性 7 使用专用 CFI 双副本。虚拟地址转换处理 2 MiB 固件运行区和持久化介质。唤醒定时器和 Capsule 仍待扩展。

- `python test_runtime.py` 编译 AArch64 PE 探针，检查枚举、追加、只读保护、容量、退出 Boot Services、映射转换和退出后的读写。
- `python test_efivar.py` 使用单独的 Alpine 6.12.121-0-virt 内核及匹配的 efivarfs 模块。第一次运行将指定 APK 下载到 target/runtime-linux.apk 并检查 SHA-256。PID 1 加载模块、挂载 sysfs 和 efivarfs，读取 RBootEnforced 的属性与值，写入普通非易失变量并在另一次启动后核对。原有 Linux 回归继续使用 6.12.115-0-virt。

## 图形菜单与 SPI

```powershell
python disk_images.py
python spi_image.py nand target/demo-nand.raw
python menu_run.py --spi target/demo-nand.raw
```

已有 gpt-ext4.raw 与 mbr-fat32.raw 时可跳过建盘。spi_image.py 以排他方式创建专用介质，复用时直接运行最后一行。图形窗口显示 ramfb，串口留在终端。直接测试 EL2 可以运行 `python menu_run.py --el2`。

```text
nand attach 0
mtd list
bootmenu show 30
```

在 800×600 的菜单中用上下键或数字选择，回车启动，Q 或 Esc 取消。USB 输入支持 xHCI 直连或一级 Hub 上的一把 HID Boot 键盘，菜单退出时复位控制器并归还 DMA。串口继续可用。此实现针对引导选择，鼠标、通用 HID 报告和 EFI GOP 为后续范围。

持久化仿真介质使用单独的 virtio-blk 盘，头部为 RBSPI001，驱动核对类型和扇区数。8 MiB NOR 使用 `python spi_image.py nor target/demo-nor.raw` 创建，接入后执行 `sf attach 0`。128 MiB NAND 使用 2 KiB 页、64 字节 OOB 和 128 KiB 擦除块。每页占 5 个扇区，反码保存便于稀疏文件模拟擦除态。sandbox 保持易失。真实 SPI 硬件时序、ECC 和断电一致性需上板验收。

磁盘文件系统支持 FAT32 和 ext4。SPI NOR、NAND 提供原始读写、擦除和 MTD 分区管理。

## 回归入口

```powershell
./verify.ps1 -Linux -Upgrade -System -Browser -Profiles
```

图形截图检查需要 Pillow，浏览器检查需要 Chrome 和 Playwright，重新签名需要 cryptography 及本地私钥。test_spi_persist.py 使用临时盘跨进程验证数据和坏块标记。test_gui.py 通过 QMP 发送真实键盘事件，校验屏幕选区和 Linux 命令行。Profiles 附加安全版和 EL2 Hub 测试。以上范围为 QEMU 功能回归，UEFI SCT 和物理板验收另行开展。

## NOR 增量更新

命令参数按十六进制输入。以下示例在 virt 上使用临时 sandbox，先通过 TFTP 将测试文件加载到 RAM。

```text
sf sandbox
tftp 48000000 pattern.bin
sf update 48000000 10ff0 200
sf update 48000000 10ff0 200
mtd part nor0:64K(rom)ro,64K(cfg),-(data)
mtd pupdate cfg 48000000 ff0 200
```

`sf update` 依次接收源地址、芯片偏移、长度，直接操作裸 NOR。需要分区边界与只读检查时使用 `mtd pupdate 分区名 源地址 分区内偏移 长度`，分区首尾应对齐 4 KiB。命令形式参考 [U-Boot sf](https://docs.u-boot.org/en/latest/usage/cmd/sf.html)。

RBoot 保留首尾扇区内的其他字节。每个 4 KiB 扇区独立比较，仅在需要将位从 0 改为 1 时擦除，按 256 字节页编程，整扇区回读校验后再处理下一扇区。输出 erased、pages、skipped 分别统计擦除扇区数、编程页数、跳过扇区数。更新期间掉电可能使正在处理的扇区不完整。固件升级应写入备用槽，验签并校验后切换。使用 `python test_spi_persist.py` 验证跨扇区写入及重启后的内容。
