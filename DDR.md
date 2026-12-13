# ARM64 DDR 初始化框架

[SPL 库入口](src/spl/lib.rs)将[早期 DM](src/dm/early.rs)、[RAM 设备规则](src/dm/ram.rs)、[DDR 驱动](src/drivers/ram/mod.rs)和交接代码编译为独立的 no_std rlib。保留 ddr 库名及 target/ddr 产物路径，方便现有构建和测试脚本调用。前级在片上 RAM 建栈，代码、参数、训练固件、控制器状态、异常处理和日志缓冲区均须位于可用的 ROM 或片上 RAM。进入前级时只运行一个核，关闭 MMU 和数据缓存，暂停访问 DDR 的 DMA。

## 复现

在项目根目录运行，沿用 README 的 Rust、LLVM、QEMU 和 WSL2 dtc 环境。

```powershell
./profiles.ps1 imx8mp
python test_ddr.py
python test_imx.py
python spl_run.py "boottrace early" "ddr info" "boottrace show" "clk list"
```

生成 target/rboot-imx8mp.bin 后执行 `python ddr_build.py` 生成 target/ddr/libddr.rlib、qemu-imx8mp.elf 与 qemu-imx8mp.bin。构建脚本将二阶段长度与 CRC32 写入前级，更新二阶段后需要重建前级。原有五个二阶段构建保持独立。QEMU 前级使用 [EVK 的 SPL 地址配置](https://github.com/u-boot/u-boot/blob/v2025.10/configs/imx8mp_evk_defconfig)，由 QEMU loader 装入。实板启动镜像需要额外的 Boot ROM 封装、板级驱动和后续加载程序。

| 路径 | 执行内容 | 证据 |
|---|---|---|
| cold | 板级控制器按档位初始化，成功后测试 RAM | [主机测试](tests/ram/ddr_tests.rs)使用模拟控制器和内存，覆盖时序、故障和重试 |
| prepared | 直接检测已有 RAM | [QEMU 前级](bsp/imx8mp_evk/spl/stage.rs)从 EL3 启动，检查 DTB 头部及区间、RBoot 入口和 CRC32，搬运后读回校验，再进入二阶段 |
| 原二阶段 | QEMU 直接进入 RBoot | [独立回归](test_imx.py)覆盖 UART2、设备树、EL1 MMU、Hush 和 ARM64 交接探针 |

QEMU 预装内存，串口标记为 `ddr ocram prepared`、`ddr probe ok 1m` 和 `spl copied crc ok`。这些标记说明内存检测和前级执行路径通过。物理 DDR 训练、总容量、信号裕量和温度稳定性需要板测。入口头检查只识别格式，镜像认证由可信启动链负责。

## 早期设备发现和启动交接

[通用 SPL](src/spl/boot.rs) 将发现和内存检测分为两个阶段。`Boot<Discovered>` 从编译进 OCRAM 镜像的设备树取得内存窗口，接收 cold 或 prepared 的 Ready 结果后核对范围。`Boot<Tested>` 负责校验源区、目标区、外部 DTB 和 CRC32。板级入口负责串口、地址布局、计数器、缓存同步以及最终跳转。加载源支持 QEMU 预置缓冲区和 [SD、eMMC Boot0/Boot1 与 SPI NOR 签名 FIT](SPL_MEDIA.md)。

[早期设备模型](src/dm/early.rs) 使用固定 32 项表，按 bootph-all 和 bootph-pre-ram 标记筛选可用节点。设备之间的引用通过 phandle 解析。父节点和资源提供者先于使用者执行回调。缺失依赖、重复句柄、参数截断、环和容量超限都会中止发现。RAM 使用根节点下的单个 memory 节点及其第一个 reg 区间。自定义 BSP 需要标注依赖节点和各级父节点。

[资源控制](src/drivers/ram/resources.rs) 提供 Syscon 寄存器范围、连续位域、分频、复位极性、GPIO 电平、引脚复用、电压选择和电源域开关。控制项生成 Sequence 操作，由 Bus 实现实际硬件读写。分频器使用除数减一编码，稳压器使用等步长电压表。具体控制器可以提供专用操作。命令中的资源清单来自启动设备树，仅反映描述信息。

| 命令 | 结果 |
|---|---|
| `boottrace early` | 从当前启动树重建带标记设备的依赖顺序 |
| `ddr info`、`ddr training` | RAM 设备范围、SPL 自检区、训练次数或预置内存标识 |
| `boottrace show` | 前级发现、自检、布局检查、搬运和主程序初始化的分段耗时 |
| `clk list`、`reset list`、`gpio list`、`pinctrl list` | 时钟、复位、GPIO 和引脚控制节点。单独执行 `reset` 会重启 |
| `regulator list`、`power list`、`syscon list` | 供电与系统控制资源 |

预加载路径的前级通过 x1 传入 [RBSPL001 记录](src/spl/handoff.rs) 的固定地址 0x00946000，x0 继续传入 DTB。记录长度为 128 字节，包含 RAM 区间、检测范围、训练速率与次数、设备数、镜像 CRC32、计数频率和五个时间戳，最后一项存储记录 CRC32。介质路径使用 152 字节的 RBSPL003，记录来源、TF-A 路径、副本编号、版本和介质校验时间戳。二阶段兼容 RBSPL002。二阶段在开启 MMU 前复制并校验记录，之后再核对 RAM 范围。直启时可直接查看二阶段耗时。时间从 Rust 入口开始计算，按本次启动的计数器频率换算为微秒。

[独立 ARM64 测试镜像](tests/ram/ddr_sim.rs) 仅在启用 ddr_sim 的构建中运行。模拟器使用片上缓冲区、测试字节和模拟寄存器，先让两个档位都超时并检查测试区保持原值，再让首档收到失败消息、备用档通过。随后进入常规预置 RAM 路径。模拟结果只在串口中报告，交接记录只描述实际运行路径。

## 板级接入

1. 用 Plan 描述一个连续内存区、独占测试区、保留区和各阶段的时间及轮询次数上限。选择 Source::Cold 或 Source::Prepared。冷启动档位按速率严格递减，每档独立指定 ID、目标 MT/s 和有序的 1D、2D 训练点。最后一个训练点使用该档目标速率。档位须来自板厂验证过的参数组合。
2. 实现 Controller。start 发起一次操作，poll 每次推进一小步，返回 Pending、成功或板级错误码。now_us 提供单调微秒计数，watchdog 服务独立硬件看门狗。为最长训练步骤配置超时，为最长寄存器表预留轮询次数。硬件总线挂死时依靠独立看门狗复位。
3. 在板级实现 Memory，使用易失读写与屏障。调用 cold 或 prepared，只有返回 Ready 后才允许开缓存、发布内存区、装载下一阶段。Ready.bank 来源于板级声明，Ready.tested 是实际检测范围。故障记录包含档位和步骤，读写失配携带地址、期望值和实测值。
4. 实板驱动可用 [Sequence](src/drivers/ram/sequence.rs) 逐项执行可信寄存器表。start 创建序列，poll 调用序列的 poll，每次至多执行一项。Bus 负责限定地址、访问宽度及硬件顺序。status 返回执行位置和最近读值。写一清零等特殊寄存器按手册直接写入。恢复时新建序列。

| 步骤 | 板级职责 |
|---|---|
| Power、Reset、Clock | 确认电源轨和复位时序，配置并等待时钟稳定 |
| Controller、Phy | 设置地址映射、刷新、时序和 PHY 参数，保持主机流量关闭 |
| Train(point) | 切换频点，载入对应训练固件和参数，收取训练结果并保存校准值 |
| Calibrate、Dfi、Enable | 应用校准结果，完成 DFI 握手，恢复刷新，开放内存端口 |
| Recover | 关闭访问并复位到可重新初始化状态，恢复失败立即退出 |

训练、校准、DFI 或内存自检失败后，框架先执行 Recover，再按配置选择下一档。供电、复位、时钟、控制器、PHY 配置和端口开启错误在恢复后直接返回。每档最多一次，成功返回选定档位、尝试次数和最近一次降频原因。板级驱动应在恢复前保存详细诊断，恢复失败时上层收到恢复错误。

## 寄存器表与 PHY 训练

[Platform](src/drivers/ram/platform.rs) 实现 Controller。每个 Settings 绑定一个档位，每个 Frequency 对应一个训练点。构造时核对档位、频点、固件类型与长度，以及各阶段寄存器表是否齐全。Board::select 决定 Bus 操作的目标。引脚复用完成后才访问 PMIC，随后依次执行复位、时钟、控制器及 PHY 配置。板级代码负责实现 MMIO 和 PMIC 传输，核对寄存器范围、访问宽度与时序。

[Trainer](src/drivers/ram/phy.rs) 采用 i.MX8M PHY 字索引。每个训练点先切换时钟，接着按小端半字写入 32 KiB IMEM 与 16 KiB DMEM，再完整读回。每轮最多处理 32 个半字，单点传输与校验共需 1536 轮。poll_limit 还要覆盖频率切换、参数表、消息与结束操作。固件由 BSP 提供，传入前应完成来源校验和对应尺寸的填充。

训练过程中分别处理主消息、流消息头与参数。单条流消息最多接收 256 个参数，消息握手由外层超时和看门狗覆盖。收到成功消息后暂停 PMU，由 Board::capture 读取结果。LPDDR4 的 1D 点可以调用 Cdd::read_lpddr4 获取两通道的读写延时，再用 imx8mp_timings 从原始 DRAMTMG2 和 RANKCTL 计算新值。板级实现负责保存每个频点的结果、通过 finish 释放 PHY 访问权，并在 DFI 握手前的控制器可写阶段应用时序。参考 [训练流程](https://github.com/u-boot/u-boot/blob/v2025.10/drivers/ddr/imx/phy/ddrphy_train.c)、[消息握手](https://github.com/u-boot/u-boot/blob/v2025.10/drivers/ddr/imx/phy/ddrphy_utils.c) 和 [i.MX8M 控制器时序](https://github.com/u-boot/u-boot/blob/v2025.10/drivers/ddr/imx/imx8m/ddr_init.c)。

[主机测试](tests/ram/ddr_platform_tests.rs) 使用模拟总线和测试字节数组，覆盖 1D/2D、双通道结果、流消息、PMIC 错误、读回失配、握手超时与降频。真实 PMU 固件和板级电气参数需单独准备。

## QEMU 内存布局

| 范围，右端开区间 | 用途 |
|---|---|
| 0x00920000 至 0x00946000 | 前级代码、常量、数据和 BSS，链接器限制 152 KiB |
| 0x00946000 至 0x00946098 | SPL 交接记录 |
| 0x00960000 | 向下增长的初始栈顶 |
| 0x40000000 至 0x50000000 | 监控 DTB 声明的 256 MiB 窗口 |
| 0x40000000 至 0x44000000 | 保留 DTB、0x40200000 的 RBoot 和 0x42000000 的交接探针 |
| 0x44000000 至 0x44100000 | 独占破坏性自检区，完成后清零 |
| 0x45000000 至 0x46000000 | 二阶段暂存窗口，最大 16 MiB |

自检区须按 8 字节对齐，长度取 16 字节到 1 MiB 之间的二次幂。先验证加法溢出、窗口边界和保留区重叠，再执行 64 位行走 1 和 0、二次幂偏移地址别名、全区地址相关图案及反码逆序校验。实际硬件地址线故障可能把写入映射到别处，冷启动自检应安排在装载重要数据之前。

[SPL](src/spl/load.rs) 在内存自检通过后检查源区、目标区和保护区边界，从暂存窗口复制到 0x40200000，并在跳转前同步指令缓存。QEMU loader 依然负责预装 DTB、交接探针和暂存镜像。CRC32 用于检测搬运错误和构建版本错配。回归测试还覆盖 DTB 缺失、超长或内存范围不一致、二阶段缺失和镜像尾字节损坏。

## 实板验收

i.MX8MP 接入可参考 [U-Boot DDR 驱动](https://github.com/u-boot/u-boot/tree/v2025.10/drivers/ddr/imx)、[EVK LPDDR4 时序](https://github.com/u-boot/u-boot/blob/v2025.10/board/freescale/imx8mp_evk/lpddr4_timing.c) 和 [训练固件与镜像构建说明](https://docs.u-boot.org/en/latest/board/nxp/imx8mp_evk.html)。工程当前提供框架和模拟器入口。具体板卡需补齐 PMIC、PLL、DDRC、PHY、训练固件与时序表，并逐板核对颗粒、位宽、rank 和布线。

验收时记录板号、颗粒、固件摘要、各频点结果、耗时与降频原因。先做冷上电、热复位和看门狗复位，再做各 rank 边界与全容量测试、温压变化、长时间压力、Linux 内存布局和 DMA 一致性检查。低功耗恢复需另行验证训练上下文保存与恢复。
