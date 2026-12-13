# i.MX8MP EVK 从 SD 卡启动 RBoot

这个配置在 QEMU 10.2 的 imx8mp-evk 模型上运行。QEMU loader 把前级放入 0x00920000，从 USDHC1 连接的 SD 镜像读取签名 FIT 的工作由 Rust SPL 完成。卡内包含 RBoot 和监控 DTB。前级内部另有用于设备发现的早期 DTB。DDR 由 QEMU 提供，前级执行 1 MiB 自检。

## 直接运行

解压含预构建固件的发布包，在根目录执行以下命令。需要 Python 和可执行的 qemu-system-aarch64。

```powershell
python sd_spl.py --prebuilt "boottrace early" "boottrace show" "ddr info"
python sd_spl.py --prebuilt
```

第一行执行串口命令后退出，第二行进入交互模式。预期看到 `sd slot=a version=2 verified`、`spl copied crc ok` 和 RBoot 提示符。运行 `boottrace show` 可分别查看 SD 加载与校验、布局检查、复制和主程序初始化耗时。耗时受模拟器和宿主负载影响。

## 重新构建

沿用 README 的工具链与 WSL2 ubuntu-jammy 的 dtc。SD 版 SPL 使用 [独立 Cargo 清单](bsp/imx8mp_evk/spl/Cargo.toml)。签名使用项目已有开发环境及 cryptography，RBOOT_SIGN_KEY 对应的私钥须匹配 firmware.pub。预构建运行只使用打包的二进制文件。

```powershell
./profiles.ps1 imx8mp
python sd_spl.py "boottrace show"
python test_sd_spl.py
```

构建输出在 target/ddr 中。sd-spl.bin 为前级，sd.dtb 来自 [SD 设备树](bsp/imx8mp_evk/spl/sd.dts)，spl-sd.raw 为 8 MiB 测试卡。构建会更新该镜像，QEMU 运行采用临时快照。常规预加载入口 `python spl_run.py` 独立保留。

## 介质和校验

| 副本 | 起始扇区 | 偏移 | 单份上限 | 演示版本 |
|---|---:|---:|---:|---:|
| A | 2048 | 1 MiB | 2 MiB | 2 |
| B | 8192 | 4 MiB | 2 MiB | 1 |

[控制器驱动](src/drivers/mmc/imx_usdhc.rs) 按 [QEMU i.MX8MP 的 SD 接线](https://github.com/qemu/qemu/blob/v10.2.0/hw/arm/imx8mp-evk.c) 和 [USDHC 寄存器模型](https://github.com/qemu/qemu/blob/v10.2.0/hw/sd/sdhci.c) 实现轮询式单块读取。设备树提供控制器地址，当前支持第一个控制器 0x30b40000。卡初始化支持 CMD8 和 ACMD41，依据 OCR 的 CCS 位选择扇区或字节寻址。每次等待都有计数器和轮询次数限制。

[加载器](src/spl/fit.rs) 先读首扇区，检查 FIT 长度，再按 512 字节读入 0x45000000。FIT 使用项目 RBOOT-FIT-V1 Ed25519 签名和内嵌 SHA-256 哈希。由 configurations/default 选中的配置 指向未压缩的 ARM64 firmware 和 flat_dt 节点。签名、板型、版本、入口头、DTB 和内存范围通过后，将 DTB 写入 0x40000000，将 RBoot 搬到 0x40200000。介质交接记录 RBSPL003 长 152 字节，额外保存槽位、版本和读卡校验完成时间。二阶段兼容原 RBSPL001 和 RBSPL002 记录。

该配置优先读取 A，读取或 FIT 验证失败时尝试 B。演示镜像的两份固件来自同一二阶段二进制，版本字段不同。这里的版本用于追踪选择结果。持久化试启动计数、防降级版本水位和 Linux A/B 健康确认属于不同的启动策略。双份均失败或无卡且后续介质均不可用时，串口输出 `spl recovery required` 并停在 OCRAM，需更换有效测试镜像后复位。

## 验证边界

[回归脚本](test_sd_spl.py) 验证主副本启动、ARM64 交接探针、镜像内容保持、签名损坏、长度越界、其他板型签名包、内存范围不符、双副本损坏及无卡。异常注入使用临时卡镜像。测试中的交接探针单独放在 0x42000000，仅用于二阶段 booti 验收。

实板仍需接入 Boot ROM 封装、时钟和供电、引脚、DDR PHY 训练、TF-A 与板级信任根。本页覆盖 SD 直接交接。其他介质和 TF-A 验证见[多介质启动](SPL_MEDIA.md)。
