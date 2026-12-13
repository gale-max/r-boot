# i.MX8MP SPL 签名 FIT 与 NOR 双镜像启动

## 预构建包演示

在解压目录运行。测试环境为 Windows、Python 3.13、QEMU 10.2.0。每个命令都新建临时 NOR 镜像，模拟器退出后清理。包中提供测试公钥和配套的已签名镜像。

```powershell
python nor_lab.py boot
python nor_lab.py update
python nor_lab.py rollback
python nor_lab.py update --mib 8
python test_nor_boot.py --prebuilt
```

- boot 从 W25Q256 的 A 槽读取版本 1，在串口检查 `spi sfdp 32 mib addr=4` 和 `source=spi-nor slot=a version=1`。
- update 在首次启动时从 SD 读取版本 2，安装到 B 槽。脚本在看到 RBoot 提示符后重启并发送 c 确认，串口显示 `nor confirmed`。
- rollback 保持同一 QEMU 进程运行，跳过确认。检查两次 `nor trial` 和最终的 `nor automatic rollback`，之后 boottrace 应显示 A 槽。
- 选项 --mib 8 使用 W25Q64。完整测试还覆盖中断写入、双记录恢复、错误签名、同版本更新和 B 到 A 的反向升级。测试版本共用一份 RBoot 程序，版本号随签名配置变化。

## 用 mkimage 构建

准备 README 中的编译环境。WSL2 ubuntu-jammy 使用 device-tree-compiler、u-boot-tools、openssl 和 TF-A 交叉编译工具。此次互通测试使用 mkimage 2022.01+dfsg-2ubuntu2。脚本首先检查环境变量 MKIMAGE，其次检查工程下 target/fit-tools/usr/bin/mkimage，最后使用 WSL 的 PATH。

```powershell
./profiles.ps1 imx8mp
python mkfit.py --bits 2048 --managed
python nor_lab.py update
python mkfit.py --bits 4096
```

[构建器](mkfit.py)写出 ITS，以 `mkimage -f boot.its -k KEYDIR -K control.dtb -r` 签署配置，备用镜像增加 -E 生成外置数据。首次使用会按需构建 QEMU 专用 BL31。默认每次生成临时测试密钥。保持同一信任根时，--keys 指向 WSL 可访问的密钥目录，包含对应位数的 dev.key 和 dev.crt。私钥只供主机签名使用。--version 设定升级版本，备用镜像使用前一版本。例如使用已有密钥构建版本 8 的测试套件：

```powershell
python mkfit.py --bits 2048 --managed --keys /path/to/keys --version 8
python nor_lab.py update --version 8
```

输出在 target/ddr。rsa2048.bin 和 rsa4096.bin 为配套 SD 启动前级，.raw 文件包含两份签名 FIT。--managed 额外生成 NOR 优先的 nor-control.dtb、使用控制器片选的 nor-spl.bin 和仿真桥接版 cs.bin。工程默认 [SD 和多介质前级](SPL_MEDIA.md) 沿用 Ed25519。各配置独立编译，RSA 配置只接受其内嵌控制树中的公钥。

## 签名覆盖范围

[验签器](src/spl/fit_rsa.rs)实现 [U-Boot FIT 配置签名](https://docs.u-boot.org/en/latest/usage/fit/signature.html) 的 SHA-256、RSA-2048 / RSA-4096、PKCS#1 v1.5、指数 65537 组合。控制树公钥位于 /signature/key-dev，required 为 conf。使用 signature-1、hash-1、key-name-hint 为 dev 的配置。板型与版本由根节点 compatible 和 rboot,version 提供。默认配置引用 firmware、loadables 和 fdt，交接地址见[多介质指南](SPL_MEDIA.md)。

SPL 根据实际配置引用重新计算参与签名的节点集合，按 [U-Boot FDT 区域规则](https://github.com/u-boot/u-boot/blob/v2025.10/boot/fdt_region.c)依次散列结构令牌及 hashed-strings 指定的字符串表前缀。各载荷另行校验签名树内的 SHA-256。外置数据同时检查槽内偏移、大小和设备容量。当前范围限于上述 SPL 配置，virt 的 Linux bootm、HTTP 升级和 EFI 信任策略保持原有行为。

## NOR 布局和恢复

| 区域 | W25Q64 | W25Q256 |
|---|---:|---:|
| 记录 0，4 KiB | 0x80000 | 0x80000 |
| 记录 1，4 KiB | 0x81000 | 0x81000 |
| A 槽，2 MiB | 0x100000 | 0x100000 |
| B 槽，2 MiB | 0x400000 | 0x1100000 |

[驱动](bsp/imx8mp_evk/ddr/ecspi_flash.rs)通过 JEDEC ID 限定支持的芯片，读取 SFDP 基础参数表，核对容量、地址宽度、4 KiB 擦除类型及可用的页大小字段。QEMU 的 W25Q64 缺少 SFDP 表，使用已知 JEDEC 参数。W25Q256 使用 0x13、0x12、0x21 四字节地址命令。页编程按 256 字节切分，每次检查写使能、忙状态和超时，逐扇区回读校验。

[启动管理](bsp/imx8mp_evk/ddr/nor_boot.rs)在串口提供一秒选择窗口。按 u 从 USDHC1 的 SD LBA 2048 读取新 FIT，按回车按当前记录启动。新版本必须高于当前有效槽，验签后只擦写另一个槽。读回整份镜像并再次验签成功后，才在另一记录扇区写入新序号和 CRC32。重启选择序号最大的有效记录。

每次试启动先持久化扣减次数，再开启 WDOG1。仿真桥接配置使用约 6 秒，普通配置约 30 秒。两次试启动内，可在下一次复位时按 c 确认已试过且仍通过校验的候选槽。超出次数或候选校验失败时回到旧版本。确认由串口或测试脚本显式发出。Linux 用户态健康确认属于现有 virt 系统升级流程。CRC32 用于发现损坏，防止整片旧快照回放还需要硬件保护的版本水位。

## 验证边界

QEMU 的 i.MX8MP 板模型给 ECSPI 控制器接入了 MMIO 和中断，命令行外加的 NOR 还需连接片选。[测试夹具](nor_lab.py)通过 QTest 驱动这根片选线并在 OCRAM 应答。命令、地址、读写数据和状态均由客户机经 ECSPI FIFO 传输，存储由 QEMU Flash 模型处理。WDOG1 复位由 [QEMU 看门狗](https://github.com/qemu/qemu/blob/v10.2.0/hw/watchdog/wdt_imx2.c)触发。

断电用例在写备用镜像和更新记录时终止 QEMU，再重新打开同一持久化文件。实板仍需确认 Boot ROM、DDR 训练、信任根、引脚复用、时钟、跨 FIFO 突发的片选波形、看门狗复位布线及真实掉电行为。板上使用前还需核对两处记录和镜像槽与现有 Flash 布局的关系。