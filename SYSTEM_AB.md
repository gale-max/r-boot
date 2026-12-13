# Linux 系统版本管理与 HTTP 恢复

## 快速体验

在 Windows 工程根目录运行 `python recovery.py`，访问 [本机版本管理页](http://127.0.0.1:8088/)。运行环境需要 Python 3 和带 i6300ESB、e1000、virtio-blk-device 的 qemu-system-aarch64。随包的演示 FIT 已签名。

1. 选择 **Linux 系统**，上传 `target/system-1.itb`，点击“校验并写入”，再点“启动 Linux”。
2. 等待串口输出 `RBOOT_SYSTEM_OK slot=A version=1`。在该串口输入 `reboot`，等到再次出现 `port 8080`，刷新网页。此时 A 槽显示已确认。
3. 使用 `target/system-2.itb` 重复上述步骤。B 槽确认后，A 槽版本 1 保留为回滚目标。
4. 点击“回滚到版本 1”，检查待启动槽位，再点“启动 Linux”。用户态健康检查通过后按第 2 步返回，最高接收版本仍为 2。
5. 故障演示包 `target/system-3-hang.itb` 专门用于隔离测试。它会占用备用槽、提升版本上限，并在用户态健康检查阶段停止。看门狗复位后自动尝试上一组系统。建议用独立的磁盘和 Flash 做故障演示。

版本 1、2 共享同一份 Alpine ARM64 6.12.115-0-virt 内核，分别携带绑定版本的 initramfs 与独立的 SquashFS。演示系统提供 BusyBox 和最小 PID 1。实际发布可以替换内核及两个文件系统。系统与引导固件使用各自的版本空间和 A/B 记录。

## 启动方式

```powershell
python recovery.py --flash target/demo.raw --system target/demo-system.raw --port 8089
python recovery.py --flash target/demo.raw --system target/demo-system.raw --port 8089 --normal
```

两条命令分别用于维护和自动启动，同一对介质每次只启动一个实例。默认使用 target/recovery.raw 和 target/system.raw。首次运行自动创建缺失的介质。备份和恢复时将两者成对处理。

- 默认模式在每次进入 RBoot 后提供网页。点击启动仅授权本次 Linux 启动及其失败回退。运行 Linux 时网卡已移交，维护页暂停。
- `--normal` 在每次复位时优先启动待试系统，再尝试已确认系统。按 R 可在启动窗口进入网页。遇到引导固件试运行时优先处理固件确认。两套系统均失效时保留 HTTP 恢复入口。
- `--console` 进入串口，支持 `system status`、`system install 地址 长度`、`system rollback 版本`、`system cancel`、`system boot` 和 `recovery`。内存地址和长度用十六进制，版本用十进制。串口可先用原有 http 命令将升级包下载至 RAM。

## HTTP 版本管理

下面的命令通过 HTTP 访问客机。先让设备处于恢复模式。启动后等 Linux 输出确认标志并在串口输入 reboot，重新进入恢复模式再继续下一组操作。

```powershell
python http_upgrade.py versions
python http_upgrade.py upload target/system-1.itb
python http_upgrade.py boot

python http_upgrade.py upload target/system-2.itb
python http_upgrade.py boot

python http_upgrade.py versions
python http_upgrade.py rollback 1
python http_upgrade.py boot
```

传入 `--port 8089` 切换端口。执行 `python http_upgrade.py cancel` 取消待启动系统。使用 `python http_upgrade.py --firmware upload target/firmware-1.itb` 管理引导固件，相关子命令包括 boot、confirm 和 rollback。

| 方法和路径 | 用途与请求体 |
|---|---|
| GET /versions | JSON，返回固件和系统槽位、版本上限、最近失败版本、确认状态、系统 FIT 字节数与 SHA-256 |
| GET /status | 文本状态，字段用空格分隔 |
| POST /os/upgrade | 原始签名 FIT，最大 48 MiB |
| POST /os/rollback | 备用槽版本的十进制文本，例如 1 |
| POST /os/cancel | 空请求体，取消待启动版本 |
| POST /os/boot | 空请求体，记录启动请求并复位 |
| POST /firmware/rollback | 引导固件备用槽的十进制版本，之后执行 /reset |
| POST /upgrade、/confirm、/rollback、/reset | 兼容原有引导固件维护接口 |

写操作需要 Content-Length 和 `X-RBoot: recovery`。文件采用原始请求体。使用本机 Host，浏览器 Origin 应与访问地址一致。错误返回 HTTP 400 和原因。HTTP 200 表示对应操作完成。启动请求的响应先于复位，用户态结果以串口及下次进入恢复模式时的状态为准。HTTP 使用明文和本机端口转发，适用于受控维护环境。签名验证用于校验镜像来源，操作员认证需在部署时单独配置。

版本管理范围为本机两个槽。升级接受高于历史上限的新包，写入备用槽会覆盖其原有版本。取消新包会释放该槽，同时保留已接收版本上限。回滚只能选择保留的已确认版本，先重新核对版本、整个 FIT 摘要、签名、各载荷哈希及根分区，再设置待启动槽。取消回滚会保留原备用版本。历史包需另行归档。

## 存储与确认协议

系统专用盘使用固定 MBR 和 RBSYS001 标记，容量 161 MiB，扇区为 512 字节。固件在写入前检查容量、标记和分区边界。Flash 物理地址 0x07f00000 至 0x07f7ffff 存放两份交替提交的系统记录。

| 区域 | 起点 | 容量或用途 |
|---|---|---|
| 启动请求 | LBA 1 | RBOOT、槽位、版本和本次启动序号，换行后补零 |
| Linux 确认 | LBA 2 | 成功时复制本次请求扇区 |
| /dev/vda1 与 /dev/vda2 | 1 MiB 与 33 MiB | 各 32 MiB，只读根文件系统 A 和 B |
| /dev/vda3 与 /dev/vda4 | 65 MiB 与 113 MiB | 各 48 MiB，保存完整的系统 FIT A 和 B |

系统包将 kernel、ramdisk 和 filesystem 绑定在同一份签名 FIT 的默认配置中。签名算法见 [Recovery 说明](RECOVERY.md)。升级验证后先撤销被覆盖的备用版本记录，再写入根分区及 FIT，读回比对通过后发布待启动记录。写入使用 QEMU writethrough。每次启动再次校验数据，清空上次确认扇区，发布新的启动请求并保存尝试记录。

启动看门狗绑定 PCI 00:05.0 的 i6300ESB，内核展开前启用，两个计时阶段总计约 20 秒 QEMU 虚拟时间。Linux 的 [早期启动脚本](linux/init) 挂载对应的 SquashFS，检查 /etc/rboot-version，再 switch_root。新根中的 [PID 1](linux/health) 可执行 /sbin/healthcheck，成功后写入并同步确认扇区，最后停止启动看门狗。下次进入 RBoot 时按完整扇区核对确认记录。引导阶段同步错误直接换槽，未收到本次确认时复位后换槽。健康确认后的长期运行监控由应用或系统服务负责。

## 制作与验证

使用与固件公钥匹配的私钥签名，见 [开发签名说明](RECOVERY.md)。演示包依赖已准备好的 target/Image、Alpine [initramfs-virt](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/aarch64/netboot/initramfs-virt) 和 WSL ubuntu-jammy。脚本对下载的 initramfs 检查固定 SHA-256，提取 BusyBox、musl 及匹配内核的 VirtIO 和 SquashFS 模块。镜像站更新文件时请使用匹配的缓存。WSL 工具按需解包到 target/tools。

```powershell
python system_image.py 1
python system_image.py 2
python system_image.py 3 --hang
python system_image.py 4 --kernel target/Image --initrd target/custom.cpio.gz --rootfs target/custom.sq
```

自定义根分区镜像应按 512 字节对齐，容量上限 32 MiB。自定义 initramfs 和 PID 1 需实现上述挂载、确认和看门狗交接协议。客户端检查健康结果时应使用应用自身的就绪条件。示例的确认扇区用于关联启动尝试，可写磁盘的特权进程具有修改能力。硬件防回滚、实板电源故障及独立硬件看门狗需要按目标板验证。

- `python test_system.py` 验证签名、升降级、根分区故障、双槽失效与超时回退。
- `python test_http_client.py` 验证 HTTP 客户端、写入中断、健康启动后看门狗交接和手动恢复。
- `python test_system_browser.py` 使用本机 Chrome 和 Playwright 验证上传及按版本回滚。
- `.\verify.ps1 -Linux -Upgrade -System -Browser` 串行运行原有回归与系统升级测试。-Upgrade 使用开发私钥生成固件样本。-System 复用已有系统包，配合 -RebuildDisks 时重新生成。
