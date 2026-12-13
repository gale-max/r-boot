# RBoot 固件升级与恢复

## 用发行包验证

在项目根目录执行 `python recovery.py`，用 Chrome 打开 [本机恢复页](http://127.0.0.1:8088/)。需要 Python 3 和 qemu-system-aarch64。首次启动创建 64 MiB 的 target/recovery.raw，复用同一路径可跨进程保留升级状态。可用 `--flash target/another.raw --port 8089` 启动独立实例。每个文件只交给一个运行中的 QEMU 实例。

1. 切换到引导固件页，选择 target/firmware-1.itb，点击“校验并写入”。待启动槽显示 A。
2. 点击“重启设备”，等待页面显示 A 正在试运行。检查运行状态，点击“确认当前版本”。下次重启仍使用 A。
3. 上传 firmware-2.itb 并重启试运行 B。直接再重启一次，观察设备回退到已确认的 A。此时最高接收版本为 2。
4. 上传 firmware-3.itb，重启并确认 B。“回退版本”可切换到之前确认过的 A，重启生效。

三个演示包使用同一份 RBoot 二进制，版本和签名不同。它们演示状态切换。实际发布时按版本分别构建程序。本页说明引导固件升级。Linux 系统由[独立的 HTTP 版本管理和 A/B 流程](SYSTEM_AB.md)维护。

## 执行路径和恢复

QEMU 直接用 -bios 启动出厂镜像。每次复位，出厂代码先检查环境以外的槽位记录，优先尝试待启动槽。试运行标志在跳转前持久化。验证签名、版本和内容后，在 RAM 中展开镜像，停止设备，清理缓存，关闭 MMU，以 x0 传递运行槽位并进入新固件。只有正在运行的试用槽能确认自己。未确认时再次复位会撤销试运行。已确认槽校验失败时，检查另一个有记录的槽，最后保留出厂入口。

当串口提示 Press R 时，在 800 ms 内按 R 可停留在出厂固件。专用恢复启动器使用 QEMU fw_cfg 的 opt/rboot/recovery=web 选择网页，优先于 bootcmd。Ctrl+C 离开服务。使用 `python recovery.py --console` 进入串口，执行 `recovery` 也可以手工开启服务。手工开启时复位后需再次启动服务。程序卡死需要外部复位或重新启动 QEMU。

网页与 HTTP 服务由 guest 内的 Rust、smoltcp 和 e1000 提供。Python 仅准备 Flash 和 QEMU 参数。主机转发 127.0.0.1:8088 到 guest TCP 8080。GET / 和 /status 查询页面与状态。POST /upgrade 发送原始 FIT 字节和 Content-Length。POST /confirm、/rollback、/reset 使用空请求体。写操作要求 X-RBoot 请求头值为 recovery，校验本机 Host 和浏览器提供的 Origin。服务限制头部为 4096 字节，串行处理写入。使用本机受控环境，HTTP 明文且操作员身份未认证。

串口命令支持 `ab status`、`ab install 地址 长度`、`ab confirm`、`ab rollback` 和 `ab reset`。地址和长度按十六进制输入。可在 run.py 中用 `tftp 48000000 firmware-1.itb` 获取文件，按返回的实际字节数换算长度。run.py 的默认 Flash 随 QEMU 进程退出而释放。

## Flash 布局

| 物理范围，含首尾 | 内容 |
|---|---|
| 0x00000000 至 0x03ffffff | bank0 出厂启动区，升级流程保留 |
| 0x04000000 至 0x07bfffff | bank1 用户区 |
| 0x07c00000 至 0x07c7ffff | 两个环境擦除块 |
| 0x07c80000 至 0x07cfffff | 两个 A/B 状态擦除块 |
| 0x07d00000 至 0x07dfffff | A 槽 |
| 0x07e00000 至 0x07efffff | B 槽 |
| 0x07f00000 至 0x07f7ffff | Linux 系统 A/B 双副本记录 |
| 0x07f80000 至 0x07ffffff | EFI 变量双副本，含 PK、KEK、db、dbx |

每个记录使用独立的 256 KiB 擦除块。写入新副本时先写内容、代数和 CRC32，最后写提交标志，读取时选校验通过且代数最大的记录。升级先校验，再擦写非活动槽，逐字节读回比较后才提交状态。普通 MTD 写入与擦除仅允许用户区。迁移已有 bank1 前先核对末尾 4 MiB 的用途。

## 签名和发布

开发公钥 firmware.pub 编入出厂镜像。发行包只含公钥。签名工具依赖 Python cryptography 40 或更新版本。首次建立独立信任根时，在工程副本中执行以下命令。keygen 创建新的私钥并替换副本的 firmware.pub，需要配套重新构建出厂镜像及升级包。

```powershell
$env:RBOOT_SIGN_KEY = 'D:\workspace\codex-workspace\rboot-local-keys\product-test.pem'
python fit_tool.py keygen
.\build.ps1
python fit_tool.py firmware --version 4
```

保留原信任根发布新版本时沿用对应私钥，省略 keygen。签名工具默认使用项目同级 rboot-local-keys/dev-ed25519.pem。开发私钥为明文 PEM，需隔离保管。量产需独立密钥托管、硬件保护的出厂入口与版本计数、访问认证、实板看门狗和断电测试。Flash 上的最高版本限制重复安装，恢复旧 Flash 快照或丢失两份记录会影响版本判断。

升级包最大 1 MiB，解压输出上限 2 MiB。FIT 根属性 compatible 为 rboot,qemu-virt-arm64，rboot,version 为非零大端 u32。默认配置选择内联 firmware，要求 arm64、SHA-256、gzip 或原始数据。签名为 RBoot 自定义扩展，rboot,ed25519 的 64 字节置零后，在完整 FIT 前拼接 ASCII 字符串 RBOOT-FIT-V1 及一个零字节，计算 SHA-256，再由 Ed25519 签名。标准 mkimage 签名包需按此约定重新打包。参考 [U-Boot FIT 签名](https://docs.u-boot.org/en/latest/usage/fit/signature.html) 与 [启动计数](https://docs.u-boot.org/en/latest/api/bootcount.html)。

## Linux 镜像与启动项

```powershell
python fit_tool.py linux --initrd target/initrd
python disk_run.py mmc mbr-fat32.raw "diskboot mmc 0:1 /boot/Image.gz"
python disk_run.py nvme gpt-ext4.raw "diskboot nvme 0:1 /boot/linux.itb"
```

`bootm 地址 长度` 识别单个 gzip 流或内联 FIT。gzip 校验流长度、CRC32 和 ISIZE。磁盘 gzip 默认搭配 /boot/initrd，可指定其他路径或用 - 省略。Linux FIT 按 configurations/default 选择 kernel 和可选 ramdisk，要求每个数据节点有 SHA-256，使用当前工作 DTB 和 LMB 分配地址。Linux 文件的哈希和 gzip 校验用于检测损坏，信任签名仅应用于固件更新。旧版裸 Image 路径继续由 booti 和 diskboot 处理。

使用 `$env:RBOOT_FLASH='target/recovery.raw'`，关闭恢复实例后执行 `python disk_run.py nvme gpt-ext4.raw`。在串口设置启动项。

```text
setenv bootdelay 2
setenv bootcmd diskboot nvme 0:1 /boot/linux.itb;diskboot nvme 0:1
printenv
saveenv
bootmenu
bootmenu 1
```

bootcmd 默认空，支持 bootflow、diskboot、bootm、booti、bootefi 和 run 脚本项。boot 顺序尝试，bootmenu 按编号显示，bootmenu 1 立即尝试第一项。bootdelay 取十进制秒数，-1 关闭自动启动，0 立即尝试，最大 60，倒计时按键取消。setenv 后仅给键名可删除该键。环境序列化容量 2036 字节。完成后可用 `Remove-Item Env:RBOOT_FLASH` 取消当前 PowerShell 的路径设置。

## 复测

- `python test_upgrade.py` 使用随包的三个签名样本和临时 Flash，验证升级、故障回退、受保护区域及环境冗余。
- `python test_browser.py` 使用 Python Playwright 与本机 Chrome，路径可用 CHROME 环境变量指定，生成 target/recovery.png。
- `.\verify.ps1 -Linux -RebuildDisks -Upgrade` 按 [磁盘说明](DISK_BOOT.md) 准备内核，运行驱动、内存、网络、磁盘和升级测试。-Upgrade 会用与公钥匹配的私钥重新生成三个样本。
