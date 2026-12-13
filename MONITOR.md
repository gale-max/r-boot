# 串口命令、设备树与文件写入

在 PowerShell 执行 `python disk_run.py nvme gpt-ext4.raw`。默认使用 QEMU 快照，示例改动随虚拟机退出而丢弃。需要持久化时，先复制磁盘，独占打开副本，按照 test_write.py 使用 cache=writethrough 替换 snapshot=on。

## 命令与脚本

[src/shell.rs](src/shell.rs) 集中注册命令名、别名、帮助、子命令候选和枚举。[Monitor](src/main.rs) 使用同一个分派入口执行串口命令、脚本和启动项。输入 help 或 help 命令名。按 Tab 补全命令或已注册的第一级参数。上下键切换最近 16 条（可配置）记录并恢复草稿，history 查看，history clear 清空。退格删除末字符，Ctrl+U 清行，Ctrl+C 取消输入。

```text
setenv demo 'echo ${label}; fdt header'
setenv label board
run demo
load nvme 0:1 48000000 /boot/check.scr
source 48000000 ${filesize}
```

最后两行需要先放入自己的 UTF-8 文本脚本。source 省略长度时使用 filesize。支持换行、分号、整行 # 注释和变量展开，单引号包裹的 setenv 值在 run 时展开。run 可顺序执行多个变量，遇错停止。串口每行最多 512 字节，脚本最多 64 KiB，每次执行最多 256 条命令、8 层嵌套。默认配置支持 [Hush 条件、循环和短路求值](PLATFORM.md)。脚本具有串口命令的写入权限，请使用可信文件。

交互式 setenv bootcmd 保留分号分隔的候选项。可设置 `setenv bootcmd run primary;diskboot nvme 0:1`，让 primary 脚本启动失败后尝试磁盘。

## 工作设备树

```text
fdt addr
fdt list /
fdt mknode / demo
fdt set /demo status okay
fdt set /demo cells <1 0xff>
fdt set /demo data [01 02 ff]
fdt get value demo_status /demo status
fdt print /demo
fdt rm /demo data
fdt rm /demo
fdt export 48000000
fdt addr 48000000 ${filesize}
fdt reset
```

工作树用于 Linux 交接。DM、MMU 和 LMB 继续使用启动时的板级树，外置树的内存布局应与 BSP 一致。fdt addr 选择外部副本，fdt reset 恢复板级树。fdt export 导出紧凑 DTB 并更新 fileaddr、filesize。地址和长度为十六进制，DTB 按 8 字节对齐，单个文件及合并结果上限均为 2 MiB。修改在暂存区完成，通过检查后替换工作树。

```text
load nvme 0:1 48000000 /boot/board.dtb
fdt addr 48000000 ${filesize}
load nvme 0:1 49000000 /boot/boot.dtbo
fdt apply 49000000 ${filesize}
diskboot nvme 0:1
```

示例使用自备 DTB 和 DTBO。按标签引用时用 dtc -@ 生成符号表。booti Image地址 initrd地址:长度 DTB地址 和 bootm 镜像地址 长度 DTB地址 也可直接指定基树，已有合并结果时省略 DTB 地址。extlinux.conf 可按顺序加载最多 8 个 Overlay，路径相对配置文件或从分区根开始。

```text
label external
linux /boot/Image
initrd /boot/initrd
fdt /boot/board.dtb
fdtoverlays /boot/boot.dtbo
```

## 文件写入

```text
load nvme 0:1 48000000 /boot/pattern.bin
save nvme 0:1 48000000 /boot/copy.bin ${filesize}
ext4write nvme 0:1 48000000 /boot/copy.bin 80
```

在 eMMC 测试盘使用 `load mmc 0:1 48000000 /boot/pattern.bin` 后执行 `fatwrite mmc 0:1 48000000 /boot/copy.bin ${filesize}`。save 自动识别格式。目标为已有目录下的绝对路径，支持创建和截短覆盖。单次最多 512 KiB，含元数据最多暂存 1536 个扇区。ext4 要求 4 KiB 块、干净卸载且无需重放日志。写入器采用 starry-fatfs 和 ext4plus 的预发布版本。提交时逐扇区读回校验，遇到介质错误尝试恢复原内容。断电可能留下部分写入，关键系统升级请使用独立的 A/B 流程。

## 构建与回归

build.rs 使用 clang 和 llvm-ar 交叉编译 vendor/libfdt 的 C 源码（来自 libfdt-sys 0.0.3 所带 dtc，许可见 BSD-2-Clause），Rust 负责命令、内存边界、校验和 Linux 交接。runtime.c、string.h 和 stdlib.h 提供裸机适配。

执行 `./verify.ps1 -Linux` 包含 test_shell.py 和 test_write.py。测试使用 WSL ubuntu-jammy 中的 dtc、e2fsck、debugfs、fsck.fat 和 mcopy。前者在临时快照中生成外部树和 Overlay 并验证 Linux 命令行，后者使用 NVMe、SCSI、eMMC、USB 副本核对 CRC、分区外数据、独立文件系统检查和文件导出结果。
