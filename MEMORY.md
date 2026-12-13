# RBoot 驱动子系统和 ARM64 内存管理

## 启动顺序

QEMU virt 通过 BIOS 启动，单核 Cortex-A57 在 EL1 将固件复制到 0x40200000。早期串口和设备树扫描使用物理地址。DM 从 FDT 获取 RAM 上限、PCI 主桥及 MMIO 资源后，src/arch/mmu.rs 建立恒等映射，配置 MAIR_EL1、TCR_EL1、TTBR0_EL1 并刷新 TLB。随后开启 SCTLR_EL1 的 M、C、I 位，进入命令行。

驱动组织参考 [U-Boot Driver Model](https://docs.u-boot.org/en/latest/develop/driver-model/design.html) 与 [块设备操作接口](https://github.com/u-boot/u-boot/blob/master/include/blk.h)。RBoot 使用 Rust 模块、函数指针和会话对象，开发新驱动时从 src/drivers/mod.rs 的注册表接入。

| 子系统 | src/drivers 下的实现 | 服务接口与设备范围 |
|---|---|---|
| PCI | pci.rs | ECAM 扫描、功能号、BAR 测量和窗口分配。扫描通过回调将功能交给 DM 匹配和绑定 |
| Block | block.rs | 以 512 字节为单位，先检查整个请求的 RAM 范围及设备容量，再逐扇区传输。控制器提供 sector 与 stop 操作 |
| MMC | mmc.rs、sdhci.rs | MMC 负责初始化、OCR、EXT_CSD 和地址转换。SDHCI 负责时钟、命令和 PIO 数据传输 |
| NVMe | nvme.rs | NSID 1、Identify、管理队列和 I/O 队列。队列深度 8，轮询完成项和相位位 |
| SCSI | scsi.rs、virtio_scsi.rs | SCSI 层构造 READ CAPACITY(10)、READ(10)、WRITE(10) 的 CDB。传输层管理现代 VirtIO MMIO 请求队列与响应 |
| Ethernet | eth.rs | e1000 收发环和 MAC 地址，接口接入 smoltcp |
| MDIO | mdio.rs | Clause 22 读写，e1000 MDIC 后端校验地址、完成位及错误位 |
| PHY | phy.rs | 读取 PHY ID，两次读取 BMSR 处理链路丢失锁存。当前 e1000 的 PHY 地址为 1 |
| MTD | mtd.rs、cfi.rs | MTD 层负责按字节寻址、跨 bank 读取、写入权限及对齐检查。CFI 层查询 QRY、计算擦除单元、执行擦写及读回检查 |

## 内存布局

所有地址采用左闭右开区间。页表使用 4 KiB 粒度，39 位虚拟地址和 40 位物理地址。RAM 主体使用 2 MiB 二级块，末尾不足一个块时使用三级页表。除固件所在的 2 MiB 块外，RAM 均标为禁止取指。内核在关闭地址翻译后执行。

| 物理地址 | 用途 | 属性 |
|---|---|---|
| 0x00000000–0x40000000 | 低地址设备、NOR、PCI MMIO | Device-nGnRnE，禁止取指 |
| FDT 指定的高地址 ECAM 所在 1 GiB 窗口 | highmem=on 时的 PCI 配置空间 | Device-nGnRnE，禁止取指 |
| 0x40000000–0x40200000 | 初始 FDT 保留区 | Normal WBWA |
| 0x40200000–0x40400000 | 固件代码及静态数据 | Normal WBWA，可取指 |
| 0x40800000 向下 | 早期栈及运行栈 | Normal WBWA |
| 0x40800000–0x40c00000 | 4 MiB 动态堆，包含 Slab 页 | Normal WBWA |
| 0x40c00000–0x41000000 | 页表预留区，含 RAM 尾部及 no-map 所需的三级表 | Normal WBWA |
| 0x41000000–0x41200000 | 设备缓冲池 | Normal Non-cacheable |
| 0x41400000–0x41600000 | 普通页池 | Normal WBWA |
| 0x41800000–0x41a00000 | 传递 initramfs 参数时的 FDT 副本 | Normal WBWA |
| 0x42000000–RAM 末尾 | 镜像、下载及命令工作区 | Normal WBWA |

BSP 预留低端 32 MiB。当前接收从 0x40000000 起、末尾不超过 4 GiB 的单段 RAM。页池只管理固件内部缓冲，镜像加载区由命令指定。移植其他板卡时应依据内存保留区域和总线地址转换重新规划页表与分配范围。

## 动态堆、Slab 与 LMB

src/memory/heap.rs 通过 Rust GlobalAlloc 为 Box、Vec、String 及文件系统库服务。动态堆使用 1024 个 4 KiB 页。小对象按请求长度与对齐要求的较大值分配到 16、32、64、128、256、512、1024、2048 字节八个 Slab 规格。空闲对象保存下一对象偏移，页外元数据记录对象尺寸、占用数和空闲链头。最后一个对象归还时整页可供其他规格复用。大对象按页搜索满足对齐要求的连续空间。

meminfo 显示动态堆当前与峰值请求字节、Slab 页数、普通页池和 DMA 页池占用。memtest 检查各规格、跨页、释放复用、扩容、64 KiB 对齐、整堆耗尽和回收。任务模型为单核同步执行。大文件按块流入目标 RAM，文件元数据及路径使用动态堆。极端元数据可能使堆耗尽，当前固件在不可恢复的分配失败时停在 panic 控制台。

src/memory/lmb.rs 统一管理加载区的可用范围。FDT 保留记录、no-map 三级表和镜像布局见[磁盘启动说明](DISK_BOOT.md)。固件保留区与命令加载区分离。

## 分配、缓存与 DMA

src/memory/mod.rs 提供两个独立的 2 MiB 位图页池，各有 512 个 4 KiB 页。每个 64 位位图跟踪一组相邻页，单次分配范围为 1 至 64 页。分配时清零，以 Pages 对象表达所有权，释放后可复用。TCP 接收与发送缓冲使用普通页池。页池适合当前固件的连续缓冲分配，单次上限为 256 KiB。

src/memory/dma.rs 在分配设备缓冲时用 AT S1E1R 和 PAR_EL1 核对起始地址的恒等映射与 0x44 属性，限制整个区间在 32 位地址范围。QEMU virt 使用直接 DMA。描述符交给设备前和读取完成数据前使用屏障。NVMe、VirtIO-SCSI 各分配 5 页，eMMC PIO 使用 1 页中转，e1000 使用 34 页。正常结束时关闭控制器或收发队列，然后归还页。块控制器停止超时会保留相关页，阻止后续内核跳转复用仍可能被访问的 RAM。

src/arch/cache.rs 从 CTR_EL0 获得最小数据缓存行长度。cache flush 按缓存行对齐地址并执行 DC CIVAC，范围限于加载区。缓存维护和 DMA 屏障分别处理缓存内容与访问顺序。

## Linux 交接

按 [Linux ARM64 启动协议](https://docs.kernel.org/arch/arm64/booting.html)，booti 完成 Image 和 initramfs 边界检查，准备 FDT，确认 DMA 池空闲并关闭已分配 PCI 端点的总线主控。最终汇编不访问栈，按页检查映射并逐行清理已映射 RAM 的数据缓存，失效指令缓存，关闭 SCTLR_EL1.M、C、I，刷新 TLB，再将 FDT 地址置于 x0、清零 x1 至 x3 并进入 Image。整段 RAM 扫描耗时随内存容量增长。

## 验证

执行 `.\verify.ps1 -Linux`。2026-12-13 在 Windows、QEMU 10.2.0 和 Rust 1.95.0 上通过以下检查。

- 构建、rustfmt、Clippy 零警告，FDT 主机测试 4 项通过。
- 默认 256 MiB、精简 128 MiB、尾段 129 MiB、高地址 ECAM 双 NVMe、修改 DTB 均运行。129 MiB 配置中，0x480fffff 翻译成功，0x48100000 返回 translation fault。
- mmu 读取 SCTLR_EL1 和硬件翻译结果。实测 M、C、I 均为 1，缓存行 64 字节，串口属性 00、普通内存 ff、DMA 44。分配器测试覆盖连续分配、释放复用、池耗尽和越界请求。HTTP 失败和块设备越界后，两池占用均回到 0。
- 三种原始裸盘各报告 131072 个扇区。最后一扇区可读，跨末尾请求被拒绝。各盘连续 32 扇区读写 CRC32 与宿主机一致。MDIO 写入、读回并恢复寄存器，PHY ID 为 01410c20。MTD 识别两个 64 MiB bank，擦除单元为 256 KiB。
- handoff_probe.rs 编译为带 Image 头的独立入口测试，检查 EL1、M/C/I 清零、x0 所指 FDT 和 x1 至 x3 为零，串口输出 RBOOT_HANDOFF_OK。Linux 6.12.115-0-virt 带 initramfs 时输出 RBOOT_USERSPACE_OK，单独 Image 验证至 Linux version。

当前结果适用于单核 QEMU virt 的直接 DMA 环境。实板缓存一致性、非恒等 DMA 地址、SMMU、SMP 和物理设备停机时序需要平台级验证。
