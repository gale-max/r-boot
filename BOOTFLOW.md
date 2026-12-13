# 本地标准启动与 extlinux

## 启动测试盘

将工程包和磁盘包解压到同一目录，让两个 .raw 文件位于 rboot/target。进入 rboot 目录，任选一条命令。每次启动使用 QEMU 临时写快照，脚本看到 RBOOT_USERSPACE_OK 后退出。需要重建测试盘时见 [磁盘启动说明](DISK_BOOT.md)。

```powershell
python disk_run.py nvme gpt-ext4.raw "bootflow scan -lb"
python disk_run.py scsi gpt-ext4.raw "bootflow scan" "bootflow select fit" "bootflow boot"
python disk_run.py mmc mbr-fat32.raw "bootflow scan -l" "bootflow select rescue" "bootflow boot"
```

## 发现和选择

参考 [U-Boot bootflow 命令](https://docs.u-boot.org/en/latest/usage/cmd/bootflow.html)。本阶段实现面向本地磁盘的命令子集。执行 `python disk_run.py nvme gpt-ext4.raw` 进入交互串口。

| 命令 | 作用 |
|---|---|
| bootdev list | 列出 DM 已绑定的块设备和实例号 |
| bootmeth list | 列出当前本地启动方法及配置路径 |
| bootflow scan -l | 扫描并列出启动项 |
| bootflow scan -lb nvme0 | 只扫描指定实例，按顺序尝试启动 |
| bootflow list | 显示本次扫描记录，星号标识当前选择 |
| bootflow select rescue | 选择唯一标签，重复标签可用从 0 开始的十进制序号选择 |
| bootflow info | 显示当前分区、配置文件、内核、initrd 和参数模板 |
| bootflow boot | 启动当前选项，失败时返回串口 |

扫描按 boot_targets 顺序枚举块设备。未设置时使用 DM 绑定顺序。可用 usb、nvme、scsi、mmc、vblk 选择一类设备，也可以指定实例。读取每块盘的 GPT 或 MBR 分区表，按表中顺序挂载 FAT32 或 ext4。在每个分区优先使用 /extlinux/extlinux.conf，其次使用 /boot/extlinux/extlinux.conf。扫描只保留配置描述，启动时重新打开分区。dm remove 和 dm rescan 清空扫描结果。

## 启动方法

每个分区默认按 extlinux、efi 顺序扫描。使用 `setenv bootmeths efi extlinux` 调整顺序，或用 `setenv bootmeths efi` 单独扫描 /EFI/BOOT/BOOTAA64.EFI。重新执行 bootflow scan 后生效。配置解析失败时继续尝试同分区的下一种方法。EFI 应用返回成功后结束自动尝试。详见[平台手册](PLATFORM.md)。

## 启动参数

[测试配置](bsp/qemu_virt/extlinux.conf) 提供 linux、rescue 和 fit 三项。DEFAULT 指定的项排在第一位，其余保持原顺序。支持 LABEL、MENU LABEL、MENU DEFAULT、LINUX 或 KERNEL、单个 INITRD、APPEND。相对路径从配置所在目录解析，路径上限为分区根。内核可使用裸 ARM64 Image、gzip 或自带 ramdisk 的内联 FIT。设备树沿用 BSP 提供的 QEMU FDT，FDT - 表示保留板级设备树。FDT 或 DEVICETREE 可指定外置 DTB，FDTOVERLAYS 或 DEVICETREE-OVERLAY 按顺序叠加 DTBO，参见[示例](MONITOR.md)。网络 PXE 和串口启动菜单见[启动与存储指南](BOOT_SERVICES.md)。INCLUDE 和图形菜单留待扩展。PROMPT 和 TIMEOUT 可解析，自动启动倒计时取 bootdelay。

APPEND 支持 ${变量} 单次替换。省略 APPEND 时优先使用全局 APPEND，再使用 bootargs。APPEND - 清空参数。引导器在 FDT 副本的 /chosen 中写入启动参数和 initrd 地址，保留原始设备树。配置文件上限 32 KiB，每个文件最多 32 个标签，每次扫描最多 64 项，展开后参数上限 2047 字节。

以下命令从 GPT 读取分区 GUID，将其作为测试标记传给 Linux。MBR 使用磁盘签名与两位分区编号组合。part start 和 part size 以十六进制扇区为单位。part name 返回 GPT 名称或 MBR 类型描述。

```text
part uuid nvme 0:1 rootid
part start nvme 0 1
part size nvme 0 1
part name nvme 0:1
setenv bootargs rboot.uuid=${rootid}
bootflow scan -lb
```

load、fatload 和 ext4load 成功后会同时更新 fileaddr 与 filesize，值为十六进制。以下命令直接读取并启动 FIT。

```text
load nvme 0:1 48000000 /boot/linux.itb
echo ${fileaddr} ${filesize}
bootm ${fileaddr} ${filesize}
```

## 自动启动和回退

在 PowerShell 设置 `$env:RBOOT_FLASH='target/bootflow.raw'` 后启动交互串口，使用独立的持久化环境。在串口执行以下命令。

```text
setenv boot_targets nvme0 scsi0 mmc0
setenv bootcmd bootflow scan -lb
setenv bootdelay 2
saveenv
reset
```

倒计时按键可返回串口。bootflow scan -b 在内核读取、校验或放置失败时继续尝试下一项。内核接管后的健康确认和看门狗回退由[签名系统 A/B 路径](SYSTEM_AB.md)负责。普通 extlinux 配置适用于受信任的开发磁盘，扫描命令不验证配置的发布者身份。测试后执行 `Remove-Item Env:RBOOT_FLASH` 清除本次 PowerShell 的环境设置。

## 回归

`python test_bootflow.py` 使用两块测试盘和临时副本。完整 Linux 回归入口为 `.\verify.ps1 -Linux`。从旧版磁盘迁移时，先备份需要保留的数据，再用新版磁盘包或 `.\verify.ps1 -Linux -RebuildDisks` 更新测试盘。
