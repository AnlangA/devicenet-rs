# CIP 基础对象、路径与状态码

依据 CIP Vol. 1 Ed. 3.37、DeviceNet Vol. 3 Ed. 1.16。表中省略卷号的条款属于 Vol. 1。核对的是该栈使用的对象模型与编码子集。软件实测表示有可重复运行的 Rust 用例，静态核对表示检查了实现或常量。厂商号授权、全球序列号唯一性及物理复位仍需产品方确认。

## Identity（0x01）

身份编解码和同名测试在 [objects.rs](../../crates/devicenet-core/src/objects.rs)，状态字定义在 [protocol/cip.rs](../../crates/devicenet-core/src/protocol/cip.rs)。下表“数字边界”对应 `identity_numeric_limits_apply_to_single_and_all_reads`，覆盖全部 65,536 个厂商号、各 256 个主次修订取值以及错误时输出缓冲区保持原值。

| 条款与目标 | 要求与当前行为 | 实现或测试 | 结论 |
| --- | --- | --- | --- |
| 表 5A-2.1、5A-2.2，类属性 1–3 | 按所支持的实例属性和服务确定类修订号。当前修订 1、最大实例 1、实例数 1，均为小端 UINT | `classes::IDENTITY`、`identity_instance_zero_single_attributes_and_reset_types` | 软件实测 |
| §5A-2.3.1.1、表 5A-2.4，实例 1 属性 1 | 禁止 0、0xFF00–0xFFFA 和 0xFFFF。0xFFFB–0xFFFE 属于特殊应用，栈只做值域校验 | `Identity::validate_network`、数字边界 | 已修复并实测，分配资格待产品确认 |
| §5A-2.3.1.2，属性 2 | 实例 1 不得使用 Embedded Component（0xC8）。类型 0 已弃用，未当作保留值 | `Identity::validate`、数字边界 | 已修复并实测 |
| §5A-2.3.1.3，属性 3 | 产品代码非零。产品配置和产品代码的一致性由生产端保证 | `Identity::valid_field`、数字边界 | 已修复并实测 |
| §5A-2.3.1.4，属性 4 | 主修订 1–127，次修订 1–255。先主后次，各一字节 | 数字边界、`identity_instance_zero_single_attributes_and_reset_types` | 已修复并实测 |
| §5A-2.3.1.5、表 5A-2.5，属性 5 | 保留位 1、3 在单读和整读时均置零，保留调用方提供的所有权、配置和故障位 | `identity_reserved_bits_and_major_fault_reset_are_checked` | 已修复并实测 |
| 表 5A-2.6，属性 5 | 设备端结合网络、I/O 和应用状态生成扩展状态。原始状态封装仍可表示厂商字段 | [identity.rs](../../crates/devicenet-device/src/builtin_objects/identity.rs) 的 `identity_status_word` | 静态核对。自定义扩展位须由产品声明 |
| §5A-2.3.1.6，属性 6 | 不得报告零序列号。重复地址检测和显式身份查询使用相同数值约束 | `Identity::validate_network`、数字边界 | 已修复并实测，唯一性待产品确认 |
| §§5A-2.3.1.7、C-2.1.2，属性 7 | SHORT_STRING 使用单字节长度和 ISO-8859-1，最多 32 字符。原先直接复制 UTF-8，现按字符转换；例如 Å、µ、ÿ 组成的名称编码为 `03 C5 B5 FF`。无法表示或过长时拒绝整次读 | `Identity::product_name_len`、`write_name`、`identity_product_name_is_a_latin1_short_string` | 已修复并实测，含满长和差一字节 |
| 表 5A-2.3、5A-2.13，实例属性 8 及以上 | 当前基础 Identity 只声明 1–7，不声明额外语言、证书、心跳或多实例能力。类修订号 2、3 的触发条件未启用 | `Identity::dispatch_with_reset` 匹配分支 | 静态核对，未实现可选扩展 |
| 表 5A-2.13，0x0E 与 0x10 | 类与实例均支持单读，无可写属性。整个服务未实现时 Set 返回 0x08 | `identity_set_is_unsupported_at_both_levels_without_settable_attributes` | 软件实测 |
| §5A-2.4.1，Reset 0x05 | 省略参数或 0 为模拟上电，1 为恢复出厂。未实现的类型 2 及其他单字节值返回 0x20，多字节返回 0x15。先返回待执行动作，由设备端确认发送后执行 | `identity_instance_zero_single_attributes_and_reset_types`、[lifecycle.rs](../../crates/devicenet-device/src/lifecycle.rs) 的 `confirmed_reply_action` | 参数实测，物理复位待实机 |
| §5A-2.7，严重不可恢复故障 | 该状态禁止执行网络 Reset。本栈有应答能力时返回 0x10，且不产生复位动作。严重可恢复故障仍可复位 | `identity_reserved_bits_and_major_fault_reset_are_checked` | 已修复并实测 |
| §5A-2.4.2 表 5A-2.17，Vol. 3 表 5-3.1 | DeviceNet 允许选择实现整读。实例整读依次编码属性 1–7，固定前缀 14 字节，随后是带长度的产品名。类级整读未启用 | `identity_get_all_uses_the_role_supplied_status_and_product_name`、数字边界、产品名测试 | 软件实测 |

## 对象模型、分派和服务

参见 [classes.rs](../../crates/devicenet-core/src/classes.rs)、[registry.rs](../../crates/devicenet-core/src/classes/registry.rs)、[dictionary.rs](../../crates/devicenet-core/src/dictionary.rs)。回归用例见 [class_servers.rs](../../crates/devicenet-core/tests/class_servers.rs) 和 [extension.rs](../../crates/devicenet-core/tests/extension.rs)。

| 条款与场景 | 要求与当前行为 | 实现或测试 | 结论 |
| --- | --- | --- | --- |
| §4-4.1、表 4-4.2 | 类实例号为 0。类属性 2 为最大已创建实例号，属性 3 为已创建实例数，稀疏表两者可不同 | `class_queries_use_sparse_statistics_without_resolving_an_instance` 使用 101 和 2 | 软件实测 |
| §4-6、表 B-1.1 | 未注册或禁用类在最终路由处返回 0x05。已启用类的缺失实例返回 0x16。已声明服务的错误不得落到扩展重试 | `registry_uses_one_context_and_distinguishes_unknown_disabled_and_missing`、`unclaimed_operation_falls_back_once_without_repeating_matchers` | 软件实测 |
| 表 4-10.4–6 | 厂商类区间 0x64–0xC7、0x300–0x4FF。开放类的厂商属性还包含 0x900–0xCFF | `vendor_ranges_follow_tables_4_10_4_through_4_10_8` 穷举 u16 | 软件实测 |
| 表 4-10.8、§4-10.2 | 开放类的厂商服务为 0x32–0x4A。扩展不能让不存在的实例变为可用 | 上述范围用例穷举 u8，`nested_extensions_probe_each_dynamic_instance_once` | 软件实测 |
| 表 5A-3.2，Message Router 0x02 属性 1 | 对象列表为 UINT 个数及 UINT 类编号数组。默认最多 64 个不同的类，超出上限或缓冲区时返回 0x11，不交付半个列表 | `write_object_list_bounded`、`object_list_is_sorted_deduplicated_and_atomic_on_overflow` | 软件实测，定容限制 |
| 表 5A-3.2、5A-3.3，属性 2–4 与服务 | 从站提供属性 2 最大支持连接数、0x0E 和按特性启用的 0x0A。未启用可选的活动数、连接列表和整读 | [message_router.rs](../../crates/devicenet-device/src/builtin_objects/message_router.rs)、`DeviceCore::capacity` | 静态核对 |
| §§A-4.12–13 | DeviceNet 短格式 0–3 从服务数据取首字节属性号，嵌入 CIP 服务从路径取属性号。拒绝读请求多余的数据，动态枚举失败时传播错误 | `MessageBodyFormat::decode_request_parts`、`class_revision_and_invalid_requests_do_not_depend_on_dynamic_statistics` | 软件实测 |
| §3-4.6.2 | 看门狗通知与 I/O 关闭分离，向组合字典及静态类传递连接实例和四种动作，覆盖不会关闭连接的 AutoReset | `ObjectDictionary::connection_timed_out`、`timeout_reaches_every_composed_class_with_the_original_action` | 已补充并实测。默认钩子不执行产品动作 |

## 静态 Assembly 和连接属性

见 [classes/assembly.rs](../../crates/devicenet-core/src/classes/assembly.rs)、[io.rs](../../crates/devicenet-core/src/io.rs) 与 [objects.rs](../../crates/devicenet-core/src/objects.rs)。

| 条款与场景 | 要求与当前行为 | 实现或测试 | 结论 |
| --- | --- | --- | --- |
| 表 5A-5.2、5A-5.3 | Assembly 类修订号 3，类级 Set 未定义。该栈静态映射由具体后端注册，通用接口用 u16 实例号 | `class_queries_use_sparse_statistics_without_resolving_an_instance` | 软件实测，实例编号分区需结合设备模型 |
| 表 5A-5.4，实例属性 1、2、5 | 静态装配未声明成员列表和签名。动态与可变装配没有在该后端实现 | `AssemblyClass::instance_service` | 静态核对，仅静态装配 |
| 表 5A-5.4，实例属性 3、4 | Data 为字节数组，Size 为 UINT。读取长度不符返回 0x02，短写 0x13、长写 0x15，写入前检查 | `static_data_matches_size_before_and_after_backend_access` | 软件实测 |
| 表 5A-5.5、5A-5.9 | 输出装配实现 Data 写，Size 只读，输入装配未提供 Set。在线输出占用由 Device 层检查 | `static_services_resolve_once_and_only_write_consumed_data`、[builtin_objects.rs](../../crates/devicenet-device/src/builtin_objects.rs) | 核心软件实测，占用检查静态核对 |
| §5A-5.3、表 4-10.7 | 装配连接点和对应实例 Data 路径等价，0 不是连接点。映射端点的实例和尺寸不可用 0 作有效值 | `assembly_connection_points_are_complete_data_paths`、`assembly_endpoint_and_io_mapping_reject_zero_sentinels` | 软件实测 |
| Vol. 3 §§3-7、3-10 | 显式连接不映射装配。位选通全网命令 8 字节，单节点应用只取得自身位，节点应答上限 8 字节 | `explicit_skips_layout_lookup_and_bit_strobe_checks_both_directions` | 软件实测 |
| §§3-4.5.1–17，显式 Connection | 共享编解码处理属性 1–9、12–17。EPR 为小端 UINT 且写时回显。显式连接看门狗动作支持自动删除与延迟删除，路径长度为零 | `read_explicit_connection_attr`、`parse_explicit_connection_set`、`explicit_connection_codec_handles_get_and_set_attributes` | 常量静态核对，典型读写实测 |
| §3-4，配置失败 | 组合字典要撤销本次已经打开的参与方，防止后续应用状态误认为连接已建立 | `extended_dictionary_rolls_back_only_the_owner_opened_by_this_attempt`、`static_classes_roll_back_successful_io_opens_in_reverse_order` | 软件实测 |

## EPATH 与状态域

见 [cip.rs](../../crates/devicenet-core/src/cip.rs)、[protocol/cip.rs](../../crates/devicenet-core/src/protocol/cip.rs) 和 [adversarial_frames.rs](../../crates/devicenet-core/tests/adversarial_frames.rs)。

| 条款与场景 | 要求与当前行为 | 实现或测试 | 结论 |
| --- | --- | --- | --- |
| §§2-4.1、C-1.4.2 | 8 位逻辑值紧跟类型字节。16 位 Packed 不加填充，Padded 先加零填充。两类路径使用小端整数 | `packed_paths_encode_each_wide_component_without_padding`、`object_path_epath_round_trips_and_rejects_malformed_segments` | 软件实测 |
| §§C-1.4.2、C-1.5 | 类段可独立结束。32 位实例号和连接点仅在高 16 位为零时可映射；越界不能截断成其他目标。未实现符号、成员和间接索引路径 | `epath_class_and_wide_logical_segments_respect_type_width_and_padding`、`xorshift_decode_explicit_path_and_padded_epath_never_panic` | 软件实测，受 u16 对象地址限制 |
| 表 B-1.1、Vol. 3 §2-7.3.4 | 0 表示成功，错误必须非零。DeviceNet 无附加码时为 0xFF。通用枚举覆盖 0x00–0x2E，其余非零原始码可由 ExplicitError 保留 | `general_status_domain_excludes_reserved_and_object_specific_codes`、`explicit_error_is_canonical_across_standard_and_wire_constructors` | 软件实测 |
| 表 B-1.1，路径长度错误 0x26 | 增补 `CipError::PathSizeInvalid` 到通用状态、原始字节和反向转换。路径语法错误 0x04 与服务数据不足 0x13 仍独立 | `cip_error_and_general_status_round_trip` | 已修复并实测 |
| 表 C-2.1、C-6.1 | 校验 0xC0–0xDF 的全部基本类型代码。STIME 为纳秒，UTIME 为微秒，LTIME 为微秒时长，NTIME 为纳秒时长 | `elementary_type_codes_follow_table_c_6_1` 穷举 u8 | 类型编号软件实测，单位说明已校正。类型枚举不代表实现了所有值的序列化 |
