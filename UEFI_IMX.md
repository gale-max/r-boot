# UEFI 安全启动与 i.MX 8M Plus EVK

## 运行验证

在项目目录执行。主机沿用 Windows Rust、LLVM、Python、QEMU 和 WSL ubuntu-jammy。标准签名测试用 OpenSSL、efitools、sbsigntool，首次执行会在 target/efitools 解包工具。测试使用独立临时介质，开发私钥留在工程外。

```powershell
./profiles.ps1 all
python test_auth.py
python test_efivar.py
python test_spi_persist.py
python test_imx.py
./verify.ps1 -Linux -Upgrade -System -Browser -Profiles
```

完整回归还需要本项目的开发签名密钥、磁盘工具、浏览器和 Linux 镜像，具体见 [平台指南](PLATFORM.md) 和 [运行时指南](TRUST_RUNTIME.md)。单独执行 test_auth.py 使用临时证书和现场编译的 BOOTAA64.EFI。签名测试不依赖 RBoot 的私钥。

## UEFI 密钥和镜像策略

参考 [UEFI 2.11 安全启动](https://uefi.org/specs/UEFI/2.11/32_Secure_Boot_and_Driver_Signing.html)、[变量服务](https://uefi.org/specs/UEFI/2.11/08_Services_Runtime_Services.html) 和 [U-Boot UEFI](https://docs.u-boot.org/en/latest/develop/uefi/uefi.html)。实现入口为 [trust.rs](src/efi/trust.rs)、[runtime.rs](src/efi/runtime.rs) 和 [nv.rs](src/efi/runtime/nv.rs)。

在隔离环境下对新的第二片 pflash 操作。可用 `python menu_run.py` 测试菜单，管理证书时用下列串口启动命令。先把自己的 .auth 放到 target 下，签名私钥放在 TFTP 服务目录以外。

```powershell
python -c "from run import command,TARGET;from recovery import flash_drive;import subprocess;subprocess.run(command(TARGET)+flash_drive(TARGET/'uefi-vars.raw'))"
```

首次注册由现场操作者控制。建议先注册 db、dbx、KEK，再注册 PK 并确认用户模式。各命令从文件读取长度。更新签名须使用与安装动作一致的属性，append 使用 APPEND_WRITE。

```text
secureboot status
tftp 48000000 db.auth
secureboot update db 48000000 ${filesize}
tftp 48000000 KEK.auth
secureboot update KEK 48000000 ${filesize}
tftp 48000000 PK.auth
secureboot update PK 48000000 ${filesize}
secureboot status
tftp 48000000 db-signed.efi
bootefi 48000000 ${filesize}
```

| 数据库 | 用户模式的授权 | 用途 |
|---|---|---|
| PK | 当前 PK | 单个 X.509 平台证书，授权空负载可删除并进入 SetupMode |
| KEK | PK | 授权镜像数据库更新 |
| db | PK 或 KEK | 允许证书和 SHA-256 镜像摘要 |
| dbx | PK 或 KEK | 吊销优先于允许 |

固件命令和 EFI SetVariable 共用更新检查，支持 EFI_SIGNATURE_LIST、EFI_VARIABLE_AUTHENTICATION_2、PKCS#7 和递增时间戳。设备重启后保留时间戳。测试脚本 [test_auth.py](test_auth.py) 展示证书生成、签名、追加、撤销、重放拒绝、删除 PK 和通过 EFI 应用注册的完整过程。dbx 可用 `secureboot update dbx` 替换，用 `secureboot append dbx` 追加。命令参数均为变量名、地址、长度。

启动前检查 PE32+ Authenticode，覆盖入口和子镜像 LoadImage。支持 SHA-256 和 RSA PKCS#1 v1.5，证书范围为直接信任签名证书或由库中证书直接签发的签名证书。当前范围限于短链，完整路径约束、时间戳吊销、其他算法和 UEFI SCT 留作后续验证。标准数据库更新在 ExitBootServices 前进行。普通变量支持运行期持久化。未注册 PK 时默认开发版允许未签名 EFI，secure 配置沿用项目 Ed25519 签名。注册 PK 后改用标准数据库验证 PE。原生 Linux 入口要求签名 FIT，A/B 固件更新继续使用 firmware.pub。

第二片 pflash 的物理地址 0x07f80000 和 0x07fc0000 为两份独立记录，每份占 256 KiB。写入新代、CRC 和数据，经读回校验后发布提交标志。Linux 测试通过 efivarfs 创建 RBootTest，在另一个 QEMU 进程读回属性 7 和值 42。复用旧 flash 前备份并核实最后 512 KiB。空白介质使用 0xff。缺少持久化后端时普通易失变量仍可用。

信任边界包含出厂入口、pflash、板级设备树、管理员控制台和首次注册过程。CRC 用于发现写入损坏。量产需要硬件根、写保护、独立可信变量存储和离线快照防回滚。HTTP 管理面应隔离。自定义签名样本 `target/signed.efi` 配合 secure_run.py 使用。以上 TFTP 示例的 db-signed.efi 需使用 db 对应私钥通过 sbsign 生成，建议另取文件名以保留已有样本。

## NXP i.MX 8M Plus EVK

[板级源码](bsp/imx8mp_evk/mod.rs) 对应 `./profiles.ps1 imx8mp`。独立入口支持 EL3 测试入口与 EL2 交接，进入 EL1 后共用设备模型、内存管理和命令框架。UART2 基址 0x30890000。QEMU 的第二个串口作为终端。

```powershell
qemu-system-aarch64 -M imx8mp-evk -m 1G -display none -monitor none -serial null -serial stdio -device loader,file=target/imx8mp.dtb,addr=0x40000000,force-raw=on -device loader,file=target/rboot-imx8mp.bin,addr=0x40200000,force-raw=on,cpu-num=0
```

实板定位为二阶段载荷。前级 SPL 或受信固件负责 DDR、引脚复用、UART2 24 MHz 时钟和异常级配置。需预留 0x40000000 起的工作区，放置板级 DTB 与二阶段镜像，进入时关闭地址转换并完成缓存同步。板级监控 DTB 只描述前 256 MiB 和串口。复位依赖平台 PSCI。test_imx.py 验证 QEMU 上的串口、设备树、EL1 MMU、脚本和 ARM64 交接探针。完整 Linux 在 virt 上验证。真实 EVK 上电、Boot ROM 镜像封装、DDR 训练、板载以太网和 eMMC 仍待实板工作。
