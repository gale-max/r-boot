# i.MX8MP EVK 多介质 SPL

本页介绍默认只读前级。独立的 [RSA 和 NOR 升级配置](../security/FIT_NOR.md)支持标准 mkimage 配置签名、完整 32 MiB 寻址及试启动回退。

## 运行和判断结果

在解压后的发布包根目录执行。环境为 Python 3.13、QEMU 10.2.0。预构建模式直接使用包内镜像，省略串口命令可进入交互模式。

```sh
python tools/media_spl.py --prebuilt sd    "boottrace early" "boottrace show"
python tools/media_spl.py --prebuilt boot0 "boottrace show"
python tools/media_spl.py --prebuilt boot1 "boottrace show"
python tools/media_spl.py --prebuilt nor   "boottrace show"
```

每条命令独立启动一次。检查串口依次出现 `spl entering bl31`、`BL31: v2.12.0` 和 `RBoot NXP`。随后核对 `handoff=tf-a bl31 to bl33` 以及下表的 source。QEMU loader 只装入 0x00920000 的 SPL，内存由模型提供。读盘、镜像验证、搬运和跳转均由客户机执行。

| 参数 | source | 控制器 | 镜像及 FIT 偏移 |
|---|---|---|---|
| sd | sd | USDHC1 | atf-sd.raw，1 MiB、4 MiB |
| boot0 | emmc-boot0 | USDHC3 | atf-emmc.raw，Boot0 分区内 0 |
| boot1 | emmc-boot1 | USDHC3 | atf-emmc.raw，Boot1 分区内 0 |
| nor | spi-nor | ECSPI3 | atf-nor.raw，1 MiB、4 MiB |

## 发现与回退

参考 [U-Boot xPL](https://docs.u-boot.org/en/latest/develop/spl.html) 和[设备树启动顺序](https://github.com/u-boot/u-boot/blob/v2025.10/arch/arm/mach-rockchip/spl-boot-order.c)。[早期设备树](../../bsp/imx8mp_evk/spl/sd.dts) 的 chosen 节点通过 `u-boot,spl-boot-order = &sd, &emmc, &nor;` 排序。可改为 `&nor, &sd, &emmc` 再编译 SPL。当前解析带 bootph-pre-ram 标记的已启用根级控制器路径，要求引用唯一。顺序由内嵌树决定，介质内 DTB 供二阶段使用。

[通用读取接口](../../src/spl/media.rs)按 512 字节逻辑扇区读首部，再按 FIT 总长读取，单份上限 2 MiB。[板级入口](../../bsp/imx8mp_evk/spl/stage.rs)负责探测和切换。

- SD、NOR 依次尝试 A 和 B。[NOR 驱动](../../src/drivers/spi/imx_ecspi.rs)按 [QEMU ECSPI 模型](https://github.com/qemu/qemu/blob/v10.2.0/hw/ssi/imx_spi.c)先通过 0x9f 识别 W25Q64（ef4017）或 W25Q256（ef4019），采用 0x03、24 位地址、单线顺序读。W25Q256 容量 32 MiB，当前启动窗口限制在低 16 MiB。其他 ID 会终止该介质的探测。
- [eMMC 驱动](../../src/drivers/mmc/imx_usdhc.rs)从 EXT_CSD 读取启动分区容量和配置。BOOT_PARTITION_ENABLE 为 2 时优先 Boot1，其余优先 Boot0。每分区一个 FIT，所以两者都显示 slot=a。CMD6 仅切换 PARTITION_ACCESS，轮询 CMD13 并回读，每次尝试后恢复原值，恢复失败即停机。[QEMU eMMC](https://github.com/qemu/qemu/blob/v10.2.0/hw/sd/sd.c) 测试文件依次放 2 MiB Boot0、2 MiB Boot1、8 MiB 用户区。实板按硬件分区寻址。
- 读取或 FIT 校验失败时继续下一候选，全部耗尽后输出 `spl recovery required` 并停在 OCRAM。示例主备使用同一程序，版本标为 2 和 1，方便追踪。跳转后的健康确认、试启动次数和版本回滚由上层升级策略管理。

## FIT 和 TF-A

[解析器](../../src/spl/fit.rs)参考 [SPL FIT](https://github.com/u-boot/u-boot/blob/v2025.10/common/spl/spl_fit.c)，按 configurations/default 和节点引用解析未压缩的内嵌或外置数据。项目 RBOOT-FIT-V1 Ed25519 签名覆盖 FIT 树及其哈希节点，每个被选镜像核对 SHA-256。支持[直接交接](SD_SPL.md)的 RBoot 和 DTB，以及下列三镜像配置。当前限定单个 BL33 loadable，BL32 另需适配。

| 配置项 | 内容 | 加载地址 |
|---|---|---|
| firmware | TF-A BL31，最大 128 KiB | 0x00970000 |
| loadables | RBoot BL33 | 0x40200000 |
| fdt | 板级 DTB | 0x40000000 |

[交接代码](../../src/spl/atf.rs)参考 [U-Boot SPL ATF](https://github.com/u-boot/u-boot/blob/v2025.10/common/spl/spl_atf.c) 和 [TF-A i.MX8MP 入口](https://github.com/TrustedFirmware-A/trusted-firmware-a/blob/v2.12.0/plat/imx/imx8m/imx8mp/imx8mp_bl31_setup.c)。SPL 在 0x00947000 构造 v2 bl_params，x0 传参数表、x1 传 DTB。BL31 从表中读取 BL33 入口，以 EL2h 进入 RBoot，x0 为 DTB，x1 为 0x00946000 的启动记录。RBoot 切至 EL1。

## FIT 外置数据

`fit_tool.build` 的 SPL 模式接受 external="offset" 或 external="position"。前者以 FIT 树末端向上对齐到 4 字节后为基准，后者以当前副本开头为基准。两者均使用 data-size 指明实际字节数。默认省略 external 时仍生成内嵌数据。

`python tools/media_spl.py nor "boottrace show"` 生成 W25Q64 镜像，A 副本使用 data-offset，B 副本使用 data-position。SPL 先验签，再检查外置数据范围及分区容量，从上次读取的下一个扇区继续读取。外置内容由签名树中的哈希约束，头部和载荷合计上限 2 MiB。测试还覆盖 W25Q256、外置 BL31 损坏、签名有效但位置越界、备用副本接管。本页的默认 SPL 配置只读取启动介质，运行时增量更新使用独立的 virt SPI 后端。

## 从源码重建

准备 README 工具链、匹配 firmware.pub 的 RBOOT_SIGN_KEY 和 Python cryptography。WSL2 ubuntu-jammy 需安装 dtc、make 和 aarch64-linux-gnu 交叉编译工具。

```sh
make imx8mp
python tools/build_bl31.py
python tools/media_spl.py nor "boottrace show"
```

[构建脚本](../../tools/build_bl31.py)校验 TF-A v2.12.0 源码包 SHA-256，在临时目录构建 PRELOADED_BL33_BASE=0 的 BL31。QEMU 缺少 USB 供电握手，脚本仅为该模型跳过 HSIOMIX、USB1_PHY 和 USB2_PHY 的三次上电调用。产物和许可位于 target/ddr。tools/media_spl.py 重建介质时复用已有 bl31.bin，更新 TF-A 后应先显式运行构建脚本。

多介质测试验证四条启动路径、ARM64 交接探针、改序、跨介质回退、错误入口与哈希、全部失败时阻止交接，以及快照运行前后文件摘要一致。实板验收需使用对应平台的完整 TF-A、Boot ROM 封装、时钟和引脚配置、DDR PHY 训练及真实上电测试。上述 raw 文件仅用于 QEMU。
