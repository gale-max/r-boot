# RBoot 设备模型与 QEMU virt BSP

## 从复位到第一次读盘

RBoot 参考 [U-Boot Driver Model 设计](https://docs.u-boot.org/en/latest/develop/driver-model/design.html) 的 driver、udevice、uclass 和父设备优先探测规则。实现采用 Rust 枚举、函数指针和固定容量设备表，驱动通过编译期注册，设备实例在启动和显式重扫时生成。

1. build.rs 读取 RBOOT_BSP，默认选择 bsp/qemu_virt。mod.rs 引入 start.S 和板级常量，link.ld 指定 0x40200000 重定位地址。board.py 为 run.py 提供默认硬件配置。早期 PL011 输出后，正式控制台切换到设备树中 /chosen/stdout-path 指向的直属串口，缺省选第一个已绑定串口。
2. src/fdt.rs 从 BSP 提供的只读 FDT 读取 v17 结构块和字符串表。解析器检查长度、嵌套、属性偏移和节点状态，按父节点的 #address-cells 与 #size-cells 解码 reg。/memory 决定可加载内存上限。Linux 启动时复用解析器定位 /chosen，在副本中加入 initrd 地址。
3. src/dm/mod.rs 按节点 compatible 列表顺序匹配 src/drivers/mod.rs 的注册项。status 缺省、ok 和 okay 均可用。禁用节点的子树随父节点跳过。根总线和具备空 ranges 的 simple-bus 可容纳子设备。每个 CFI reg 区间绑定为独立 bank。
4. PCI 和 VirtIO 属于启动时探测的总线。src/drivers/pci.rs 读取 ECAM、bus-range 和 ranges，扫描根总线的设备及多功能位，按设备 ID 或标准类码选择驱动。读取 BAR 掩码后恢复原配置，按大小和对齐从 MEM32 窗口分配地址。VirtIO MMIO 检查传输层签名，设备 ID 8 绑定 SCSI，ID 0 只保留传输节点。未识别的非空端点显示为 unclaimed。
5. 执行 nvme:0 read 时，DM 先激活父设备，再开启该实例的 BAR 和总线主控。Block 操作表打开控制器，完成扇区传输。每次会话动态分配 DMA 页，传输完毕后停用控制器并归还页。网络收发也按命令打开和关闭。设备树中的 [+] 表示资源已激活，介质和链路状态由具体 I/O 返回。

新增的 MDIO、PHY、MTD 层以及页池和 DMA 生命周期见 [驱动子系统与 ARM64 内存管理](MEMORY.md)。

## 实例与命令

默认 QEMU 机型的实测映射如下。所有 ID、类序号和实例号均使用十六进制。

| 类序号 | 设备 ID | 驱动实例 | 读取命令 |
|---|---|---|---|
| Block.0 | 22 | scsi:0 | blk:0 read 42000000 1 |
| Block.1 | 26 | mmc:0 | blk:1 read 42000000 1 |
| Block.2 | 2a | nvme:0 | blk:2 read 42000000 1 |
| Ethernet.0 | 27 | e1000:0 | mii:0 read 1 2 |
| Mdio.0 | 28 | e1000_mdio:0 | mdio:0 read 1 2 |
| Phy.0 | 29 | genphy:0 | phy:0 |

```text
dm drivers
dm tree
dm uclass
dm probe 2a
nvme:0 read 42000000 1
md 42000000 10
dm remove 2a
dm tree
dm rescan
dm uclass
```

remove 先停用子设备，再停用父设备，保留绑定用于再次 probe。根节点和串口保持启用。rescan 重新读取当前 FDT 和硬件枚举结果，构造新设备表后替换旧表。设备 ID 与类序号随拓扑变化，写盘前应核对映射。多个网卡可通过 dhcp:1、tftp:1、http:1 指定实例，IPv4 配置由当前命令会话共享。

## 扩展与边界

- 新增已有协议的设备型号时，在 src/drivers/mod.rs 增加匹配项，复用相应 Ops。新增块协议时，在 src/drivers/ 下增加独立模块，实现 src/drivers/block.rs 所需的打开、扇区传输及停机接口，并将打开函数注册到 Ops::Block。命令解析器根据注册表识别块驱动名称。
- 新 BSP 需要提供 mod.rs 和 link.ld，定义 FDT 入口、DMA 保留区、早期串口、加载地址、RAM 检查和复位接口。当前构建入口支持 qemu_virt、qemu_virt_el2 与 imx8mp_evk，后两者复用 virt 链接布局。i.MX8MP 的 DDR、时钟和引脚初始化由前级负责。
- 当前设备表上限为 128 项，FDT 嵌套上限为 24 层。BSP 接收起点为 0x40000000 的连续 RAM，末尾至多为 4 GiB。设备树按 QEMU 提供的可信板级输入处理。非恒等 simple-bus 地址转换、PCI 桥后总线、独立 MEM64 资源池、异步热插拔与多控制器并行 DMA 留待扩展。
- 本次验证覆盖单核 QEMU virt。VirtIO-SCSI 使用 target 0、LUN 0，NVMe 使用 NSID 1。多实例验证覆盖两个独立 NVMe 控制器。

## 文件系统访问

文件系统直接使用 Block 类的已打开设备读取扇区。分区对象约束读请求，文件系统挂载对象持有控制器会话，diskboot 完成文件加载后在 Linux 交接前关闭会话。参见[磁盘启动命令与 LMB](DISK_BOOT.md)。

## 2026-12-13 回归结果

PowerShell 执行 `.\verify.ps1 -Linux`，命令退出码为 0。当前版本的构建与验证见 [升级和恢复手册](RECOVERY.md)。

| 验证项 | 结果 |
|---|---|
| release 构建、rustfmt、Clippy -D warnings | 通过 |
| 主机 FDT 单测 | 4 项通过，覆盖截断、非法 token 与属性、单元宽度、禁用父节点 |
| 精简机型 | 128 MiB RAM 上限、设备缺失、受保护节点通过 |
| 多功能 PCI | highmem=on，00:08.0 与 00:08.1 分别读回 DISK-0、DISK-1，父设备停用、重新探测和重扫通过 |
| 修改 DTB | 禁用 Flash、未知 PCI compatible、PL011 第二候选值匹配通过 |
| 默认机型 | 复位、帮助、md 与 md.b、跨 bank 读取、CFI 擦写、EDID 与 NACK、PHY、DHCP、TFTP、HTTP 通过 |
| 块传输 | NVMe、SCSI、eMMC 各写入并读回 32 个扇区，CRC32 与宿主数据一致 |
| Linux 6.12.115-0-virt | 带 initramfs 时收到 RBOOT_USERSPACE_OK，单独 Image 验证至 Linux version 日志 |
| 磁盘启动 | NVMe 与 SCSI 采用 GPT/ext4，eMMC 采用 MBR/FAT32。三种配置均关闭网络并运行到用户态 |

## 早期设备和 RAM

SPL 与主程序共享 [设备树遍历](src/fdt.rs) 和 [早期依赖排序](src/dm/early.rs)。主程序将启动内存节点绑定到 Ram 类，启动时立即探测并保护该设备，`ddr info` 读取所绑定的区域。串口、资源清单、前级内存诊断与分段计时见 [SPL 与 DDR](DDR.md)。

### DDR 和早期 DM

SPL 先由 [early::Model](src/dm/early.rs) 发现设备并排序。[RAM 模块](src/dm/ram.rs)按 device_type 识别 memory，解析根节点下的内存区间。早期阶段要求单个有效内存节点。二阶段按 BSP 基地址选择启动内存并绑定到 Class::Ram，供内存管理和诊断命令查询。

[RAM 驱动](src/drivers/ram/mod.rs)通过 Controller 和 Memory 接口实现冷启动、已初始化内存检测及失败处理。训练程序可在片上 RAM 独立运行。SPL 仅引入所需的设备发现和控制器模块，主程序再加载完整设备模型、堆和运行时驱动。

### SPI 和 MMC

[运行时 SPI](src/drivers/spi/mod.rs)负责命令和分区，芯片操作在 [chip.rs](src/drivers/spi/chip.rs)，总线适配分别位于 [gpio.rs](src/drivers/spi/gpio.rs) 与 [sandbox.rs](src/drivers/spi/sandbox.rs)。SPL 的 [ECSPI](src/drivers/spi/imx_ecspi.rs) 管理 FIFO 和片选，[NOR](src/drivers/spi/nor.rs) 处理 SFDP、寻址、擦写和校验。[MMC](src/drivers/mmc/mod.rs)目录同时容纳运行时 SDHCI 和 SPL 使用的 USDHC。

[板级入口](bsp/imx8mp_evk/spl/stage.rs)根据早期树选择控制器。[加载器](src/spl/loader.rs)按槽位读取镜像并准备交接。[NOR 启动策略](src/spl/nor_boot.rs)管理试启动次数与冗余记录，串口、升级卡和看门狗由 [BSP](bsp/imx8mp_evk/spl/trial.rs) 提供。
