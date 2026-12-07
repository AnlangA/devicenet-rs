# DeviceNet 项目资料索引

实现范围、架构和验收顺序见 [plan.md](plan.md)。修改协议行为时，在测试用例或变更说明中标明规范版次与条款号。下列路径指向本机参考资料。

## 协议规范

| 文件 | 条款与用途 |
| --- | --- |
| `D:\协议文件\devicenet\Vol1_3.37.pdf` | CIP 卷 1 Ed. 3.37。§2-4 定义消息路由请求与响应，§3-4 定义 Connection，章 4 定义 CIP 对象模型，§5A-2、§5A-3、§5A-5 定义 Identity、Message Router、Assembly。MFC（设备类型 0x1A）查 §6-29，EMFC（0x27）查 §6-39。对照各自的必选、条件和可选项，再查 §5A-35 至 §5A-39 的 S 系列对象。附录 A、B、C 分别用于服务、状态码和数据编码。 |
| `D:\协议文件\devicenet\Vol3_1.16.pdf` | DeviceNet 卷 3 Ed. 1.16。§2-2 至 §2-4 涵盖 CAN 标识符、入网状态机、重复 MAC ID 检测和连接建立。§2-7 至 §2-9 涵盖显式消息、I/O 和分片重组。§3-5 至 §3-16 涵盖预定义连接集、I/O 模式、Group 2 Only 限制及控制器职责。DeviceNet 对象查 §5-4，必选对象查 §6-2，EDS 的网络专属要求查章 7。 |

## CT31.4-DN 工具与证据

| 文件 | 用途 |
| --- | --- |
| `C:\ODVA\CT31.4_DeviceNetConform\DNetCT.exe` | 本机测试程序，SHA-256 为 `5446C9AC3858661613ED9E8C2B19AD74E9596F160ACF942D97274269111BFDFA`。 |
| `C:\ODVA\CT31.4_DeviceNetConform\DeviceNet Protocol Test Procedure.pdf` | 按节点地址和波特率配置选择 DNetCT 测试设置，版本 2.7。 |
| `C:\ODVA\CT31.4_DeviceNetConform\DeviceNet_PCTS.pdf` | DeviceNet 适配层一致性测试规范 PUB00167，Revision CT-31。 |
| `C:\ODVA\CT31.4_DeviceNetConform\CIP_PCTS.pdf` | CIP 公共对象和服务的一致性测试规范 PUB00166R27。 |
| `C:\ODVA\CT31.4_DeviceNetConform\CIP Conformance Test Software User Manual.pdf` | CT 操作手册 PUB00182R8，用于配置 DUT、选择测试模式和读取日志。 |

CT 日志声明其测试依据为卷 1 Ed. 3.38 与卷 3 Ed. 1.16。遇到与本地卷 1 Ed. 3.37 文本不同的预期时，记录涉及的条款、CT 用例和实测报文，标记版差待核验。

本机资料目录和仓库初始盘点尚未发现反编译导出件。后续针对具体用例分析 CT 时，记录程序版本及 SHA-256、工具版本、函数名或相对虚拟地址（RVA）、CT 测试项、触发条件与预期帧或时序，并附规范条款、对照日志位置及可重复的回归用例。将直接观察与推断分别标记，硬件测试结果另记 DUT 型号、固件、配置及测试模式。

已用 **angr 10.0.7 Decompiler** 定向反编译上述哈希对应的 CT31.4-DN x86 映像，并用 Capstone 5.0.7 反汇编核对调用约定。复核时使用首选基址 `0x400000`、关闭依赖库加载，并以 VA `0x5012E0`、`0x501960` 为函数入口。构帧函数 RVA `0x101960` 接收帧上下文、分片计数和状态。生成的伪代码显示，它在上下文偏移 `+0x422` 写入长度 3，在 `+0x41B` 写入计数与 `0xC0` 的按位或结果，在 `+0x41C` 写入状态，再向下层传递帧描述符。反编译器额外推定了一个未使用形参。调用点的两次压栈和被调函数的 `ret 8` 确认了两个栈上传入的业务参数。

测试函数 RVA `0x1012E0` 引用字符串资源 `0xFB`、`0xFC`，分别标记首片的错误计数和正确计数确认。调用点 RVA `0x101441` 传入计数 3、状态 0。随后检查函数（RVA `0x0FFC10`）返回低字节 0 时，调用点 RVA `0x10146D` 才传入计数 0、状态 0。下表 GT-2000-D 日志记录号 55–63 显示，在控制器 MAC 1、设备 MAC 2 的这次测试中，`0x414 [81 C3 00]` 后设备重发首片，`0x414 [81 C0 00]` 后设备发送 `0x413 [81 41 06 07 08 09 0A 11]`。协议依据为卷 3 §2-9.3，项目用例验证错误 ACK 的重传和正确 ACK 的续传。[C 显式分片回归](crates/devicenet-ffi/tests/c/explicit_fragments.c)

## 既有设备配置与测试记录

| 配置与日志 | 能证明的范围 |
| --- | --- |
| `C:\ODVA\CT31.4_DeviceNetConform\GT-1000-D.stc`、`C:\ODVA\CT31.4_DeviceNetConform\GT-1000-D.log` | MFC（0x1A）。非完整一致性模式，只执行 DeviceNet Object 单项，日志报告零错误。 |
| `C:\ODVA\CT31.4_DeviceNetConform\GT-2000-D-0X27.stc`、`C:\ODVA\CT31.4_DeviceNetConform\GT-2000-D-0X27.log` | EMFC（0x27）。非完整一致性模式，只执行 S-Analog Actuator 单项，日志报告零错误。 |
| `C:\ODVA\CT31.4_DeviceNetConform\GT-2000-D.stc`、`C:\ODVA\CT31.4_DeviceNetConform\GT-2000-D.log` | 同型号的另一份配置按 MFC（0x1A）运行。传输层出现意外的分片 ACK 和属性响应，Group 2 Server 测试由用户取消，日志汇总为 4 个错误。 |

这些记录可用于构造软件回归的报文回放。进入后续 CT 实机验证阶段时，为 MFC、EMFC 分别保留与实际配置相符的完整运行日志。

## 厂商资料

- `D:\协议文件\devicenet\905006A_MC-DG8xx_Series_DeviceNet_MFC_User_Manual.pdf` 提供 MC-DG8xx 的 MFC 使用示例。
- `D:\协议文件\devicenet\164J204-RA-GP200_EDS_v1_2 (2).eds` 是 Brooks GP200 的 EDS 1.2，声明设备类型 39（EMFC），可对照产品身份和 Assembly 声明。
- `D:\协议文件\devicenet\P01_DEVICENET_DICTIONARY.xlsx` 可供对照设备参数与对象映射。

上述三项仅作产品实现参考。协议必选项与默认行为按两卷标准确定，Vendor ID、产品码和厂商扩展由实际产品定义。

## 条款与软件回归

| 实现范围 | 依据 | 项目内的验证入口 |
| --- | --- | --- |
| 重复 MAC 检测和 BOI 持久化 | 卷 3 §2-3、§5-4.2.3，DeviceNet PCTS 的 BOI 非法值用例 | [设备复位及存储测试](crates/devicenet-device/tests/persistence.rs)，[C 回调与旧发送令牌回归](crates/devicenet-ffi/tests/c/persistence.c) |
| Group 2 Only 分配、显式访问、Poll、释放 | 卷 3 §3-5、§3-11、§3-14、§3-15 | [主从站报文测试](crates/devicenet-host/tests/group2.rs)，[C 双端示例](crates/devicenet-ffi/examples/group2_session.c) |
| UCMM 打开与关闭、四种短格式的高位地址、三个消息组内的单帧与分片访问 | 卷 3 §2-7.2、表 2-7.4、§2-7.3、§2-9.3、§3-3、§3-5.1.3 | [UCMM 设备端](crates/devicenet-device/tests/ucmm_connection.rs)，[短格式及高位地址](crates/devicenet-device/tests/ucmm_formats.rs)，[UCMM 主从站](crates/devicenet-host/tests/ucmm.rs) |
| 两种分片、快照和重复末片处理 | 卷 3 §2-9.2、§2-9.3 及上述 CT ACK 记录 | [Poll 分片](crates/devicenet-device/tests/fragmented_poll.rs)，[EMFC 对象显式分片](crates/devicenet-emfc/tests/explicit_transport.rs)，[C 显式分片](crates/devicenet-ffi/tests/c/explicit_fragments.c) |
| INT Assembly 6/8 的输入和输出映射 | 卷 1 §6-29、§6-39 的 Assembly 数据格式和映射表 | [MFC 执行器读写](crates/devicenet-mfc/tests/actuator.rs)，[C INT 过程数据与组合更新](crates/devicenet-ffi/tests/c/profile_int.c) |
| Bit-Strobe、Multicast Poll、COS、Cyclic，确认和超时 | 卷 3 §3-5、§3-8、§3-10 至 §3-13 | [命令与组播](crates/devicenet-device/tests/predefined_commands.rs)，[COS/Cyclic](crates/devicenet-device/tests/cos_cyclic.rs)，[五模式主从互操作](crates/devicenet-host/tests/io.rs)，[纯 C 入口](crates/devicenet-ffi/tests/c/predefined_io.c) |
| 主站入网、混合节点调度、掉线恢复和配置工具访问 | 卷 3 §2-3、§3-15，特别是 §3-15.2/.3 | [入网与故障](crates/devicenet-host/tests/scanner_network.rs)，[代理](crates/devicenet-host/tests/proxy.rs)，[混合节点](crates/devicenet-host/tests/scanner_mixed.rs)，[C 多节点回归](crates/devicenet-ffi/tests/c/scanner_mesh.c) |
| MFC/EMFC 的必选 Assembly、INT/REAL 互斥及标准 S 系列对象 | 卷 1 §5A-35 至 §5A-39、§6-29、§6-39，CIP PCTS §4.33 至 §4.37 | [对象及条件项矩阵](crates/cip-semiconductor-objects/README.md)，[REAL 布局与生命周期](crates/devicenet-emfc/tests/real_profile.rs)，[C REAL 过程数据与服务](crates/devicenet-ffi/tests/c/profile_real.c) |
| Identity 的七个必选属性、整组读取及响应后复位 | 卷 1 §5A-2.3/.4、卷 3 §5-3 | [产品身份 C 回归](crates/devicenet-ffi/tests/c/product_identity.c)，[动态连接上的复位](crates/devicenet-host/tests/ucmm.rs) |

Windows C ABI 和 Cortex-M0 / Cortex-M4F 可复验入口为 [test-ffi.ps1](scripts/test-ffi.ps1)。[Kvaser 驱动级回归](scripts/test-kvaser-virtual.py) 在两个虚拟通道间传输真正的经典 CAN 帧。物理 CAN 总线的电气和时序测试、DUT 上电与断电保持、完整 CT 一致性报告属于实机验收。
