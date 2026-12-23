# DeviceNet 设备描述与 CT 声明核对

核对范围为 CIP Vol. 1 Ed. 3.37 第 7 章、§§6-29、6-39，以及 DeviceNet Vol. 3 Ed. 1.16 第 7 章。适用对象为固定配置的 MFC 和 EMFC。下文 V1、V3 分别指这两卷。STC 是 CT31.5-DN 工具的声明格式，其模板版本和字段不能替代设备的协议版本或实机测试结果。

实现见 [描述符与参数校验](../../crates/devicenet-eds/src/lib.rs)、[EDS 生成器](../../crates/devicenet-eds/src/eds.rs)、[STC 生成器](../../crates/devicenet-eds/src/stc.rs)。测试入口见 [生成与解析](../../crates/devicenet-eds/tests/generation.rs)、[在线参数对照](../../crates/devicenet-eds/tests/profile_parameters.rs)、[跨字段回归](../../crates/devicenet-eds/tests/conformance.rs)。表中“通过”和“已修复”均为软件测试结果，“静态核对”表示检查了实现和条款，没有单独运行对应工具。“受限”表示仅支持明确列出的配置。

## 本轮复现与修正

| 场景 | 修复前 | 修复后 |
|---|---|---|
| 设备厂商号 0、保留号、产品码 0、次版本 0 或序列号 0 | 生成器接受无效身份数据 | 两个写入入口都在写第一个字符前拒绝。设备的次版本须非零，文件版本仍可为 1.0 |
| 默认 REAL 输入 18 或 23 与 Bit-Strobe | 超出 8 字节后选中 INT 输入 2，与同时启用的 REAL Poll 冲突 | 选择同表示的 5 字节 REAL 输入 14。STC 和 EDS 使用同一选择结果 |
| 把传感器测量值另取名并声明可写 | 生成可写参数，设备却拒绝写入 | 别名按标准参数的访问属性和数据类型验证，超出设备实例范围时也拒绝 |
| 厂商类 0x300 的多个参数引用实例 9 和 501 | 最大实例和实例数均为 1 | 统计非零实例 ID，重复引用不累加。最大实例为 501，静态实例数为 2 |
| 原始厂商映像、关联输出装配 | 描述符均为 0，工具无法区分原始字节和固定填充，也无法识别输出写锁 | 厂商映像允许工具定义原始字节，消费方向标识关联 I/O 已打开时禁止显式写入 |
| 日期 02-29-96 | 拒绝标准允许的两位年份 | 按 1996 年校验闰日，只接受 94 至 99，不把 00 解释为 2000 |

## 文件、身份与类目录

| 条款和字段 | 要求与实现 | 验证入口 | 结论 |
|---|---|---|---|
| V1 表 7-3.1，V3 表 7-2.1 | 文件描述、设备描述依次位于前两个节。其后生成设备分类、I/O、对象类、参数和装配。各条目由分号结束 | `write_eds_body`、`emfc_full_profile_eds_matches_vol3_ch7_and_canonical_sizes` | 通过，节顺序静态核对 |
| V1 §§7-3.3.2、7-3.5.1.1 | 文本按可打印 ASCII 子集直接输出。拒绝引号、反斜线、控制符、STC 分隔符和未引号字段的分隔符 | `rejects_pipe_quotes_and_control_characters_in_every_text_field`、`rejects_backslash_escapes_and_stc_closing_paren_in_product_name` | 受限，不生成扩展字符与转义串 |
| V1 §7-3.4 | 库只写字符流，Windows 文件名及扩展名由调用者选择 | `write_eds` | 产品集成 |
| V1 表 7-3.17，§§7-3.5.3.1–4 | `DescText`、创建/修改日期和时间、文件修订号均输出。检查月份、闰日、1994–9999 年和 24 小时制。可选 HomeURL 限 http、ftp、file 的文件路径 | `validates_file_metadata_date_time_ranges`、`validates_file_metadata_delimiters`、`home_url_requires_a_supported_scheme_and_a_master_file_path` | 已修复两位年份。URL 仅做本地语法检查 |
| V1 表 7-3.18、5A-2.4，§§5A-2.3.1、6-1.1、6-5 | 厂商、设备类型、产品码、主次修订号、产品名来自设备实例 1。输出 26 或 39 对应的标准名称。设备主版本限 1–127。STC 使用序列号，EDS 不输出已废弃的 SerNum | `identity_and_file_revision_are_distinct`、`validates_identity_revisions_and_baud_rate_bounds` | 已修复。厂商号归属、序列号唯一性仍由产品方确认 |
| V3 §7-3，V1 表 7-3.18 | 不宣告 QuickConnect、跨厂商替换、厂商状态扩展或安全对象，无对应条件字段 | `write_device_section` | 不适用这些功能 |
| V1 表 7-3.19、7-3.20，V3 §7-5 | 公共分类仅使用 `Class1 = DeviceNet`，不附加子分类 | `write_device_classification_section` | 静态核对 |
| V1 §§7-3.6.1.2–3，V3 表 7-4.1 | DeviceNet 类和装配的修订号、最大实例、静态实例数、动态上限、名称和类号与对象定义对应。DeviceNet 单实例，动态上限 0 | `eds_class_attributes_and_stc_object_list_follow_online_profile`、`write_static_class` | 通过 |
| V1 表 4-10.4、7-3.5、7-3.7、7-3.8 | 厂商类按十进制类号和厂商号命名，拒绝重复和越界 ID。按链接去重统计实例，无实例链接时采用单实例 1 | `vendor_class_statistics_count_distinct_nonzero_linked_instances`、`validates_vendor_classes_and_vendor_params` | 已修复。声明模型限修订号 1 的静态类，需每个实例至少一条链接才能推导稀疏统计 |
| V1 表 7-3.21–23 | 无在线 Parameter 对象时 MaxInst=0、Descriptor=0、CfgAssembly=0，不宣告对象名和类号。直接链接的 ParamN 编号独立于实例上限 | `identity_and_file_revision_are_distinct`、`standard_and_vendor_entries_share_contiguous_udint_parameter_ids` | 通过 |

## 连接与装配

| 条款和字段 | 要求与实现 | 验证入口 | 结论 |
|---|---|---|---|
| V3 表 6-2.1，V1 表 6-29.1、6-29.6、6-39.1、6-39.6 | 至少支持显式连接和一种 I/O。标准控制器须有执行器及 INT/REAL 装配，EMFC 还须有气体实例 | `both_writers_enforce_mandatory_controller_capabilities`、`validates_capacities_vendor_uniqueness_poll_pairs_and_io_masks` | 通过 |
| V3 §§7-6.1–6，表 7-6.1–8 | Default 和各模式的兼容掩码使用 EDS 位序。逐一验证 31 种非空组合。COS 和 Cyclic 互斥。确认抑制不改变兼容掩码 | `io_info_compatibility_is_pairwise_and_independent_of_ack_suppression` | 通过 |
| V3 §§7-6.2–6 | 各 Info 条目的第 2、3 字段引用 InputN、OutputN，方向无数据时为 0 | `default_paths_match_the_selected_trigger_and_preserve_absent_directions` | 通过 |
| V3 §§7-6.7–8，表 7-6.9、7-6.11 | InputN、OutputN 分别从 1 连续编号。输出字节数、有效位数、兼容掩码、名称、路径字节数、Packed EPATH 和帮助文本 | `emfc_variants_vendor_assemblies_ucmm_and_multi_io_modes`、`strobe_mappings_use_one_bit_and_keep_default_references_contiguous` | 通过 |
| V3 §3-10，V1 §§6-29.6、6-39.8.1 | Strobe 输入不超过 8 字节，单节点消费 1 位。与普通整字节输出分条描述。回退输入保持可并用的 INT 或 REAL 格式 | `strobe_fallback_preserves_the_default_numeric_representation`、`strobe_mappings_use_one_bit_and_keep_default_references_contiguous` | 已修复 |
| V1 表 7-3.34–36、§7-3.6.8.1.2 | AssemN 对应实际实例号，字段 2 为 Padded EPATH。各成员、ParamN 与 InputN/OutputN 使用 Packed EPATH。8 位段相同，16 位段按字段分别验证 | `assembly_link_path_formats_differ_only_for_wide_segments`、`packed_link_size_and_bytes_share_the_online_epath_codec` | 已修复 |
| V1 表 7-3.38、§§7-3.6.8.1.4–7 | 消费装配的写限制为 2，厂商原始映像置位 0。字段 5、6 留空，后续成员按位长和引用成对输出 | `assembly_descriptors_distinguish_raw_members_and_bound_outputs` | 已修复 |
| V1 表 6-29.7–8、6-39.7–8 | 2/14 为状态和流量，6/18 另含设定值、覆盖和阀值，7/19 为设定值，8/20 先覆盖后设定值，21/23 为状态、流量、压力、温度 | `write_standard_members`、`mixed_switch_setting_mechanisms_and_rs01_assemblies`、`emfc_full_profile_eds_matches_vol3_ch7_and_canonical_sizes` | 长度与关键顺序通过，其余字段静态核对 |

## 参数和工具边界

| 条款和字段 | 要求与实现 | 验证入口 | 结论 |
|---|---|---|---|
| V1 §§7-3.5.1.2–18，表 C-6.1 | 标量按类型检查字节数、符号与范围。REAL/LREAL 分整数、小数、科学计数法限制有效位、指数和大小 | `validates_vendor_param_type_and_byte_len`、`validates_vendor_param_default_decimal_syntax`、`float_defaults_follow_eds_limits_before_binary_rounding` | 通过。厂商默认值接口限十进制标量 |
| V1 表 7-3.26、5A-14.8、5A-14.11 | ParamN 首字段 0，链接长度和路径来自同一编码器。字段 4–6 给出访问模式、类型和长度。只读及监控位对应实际属性。可选比例和链接字段留空 | `packed_link_size_and_bytes_share_the_online_epath_codec`、`parameter_aliases_respect_online_instance_type_and_access` | 已修复。自定义后端仍须保证厂商路径和默认值有效 |
| V1 §§6-29.6、6-39.8.1，表 6-29.13、6-39.14 | 流量、温度、压力、设定值及 EMFC 过程变量按默认映射选择 INT/REAL。MFC 不宣告过程变量，控制变量及其类型不向网络发布 | `process_parameters_track_io_format_across_close_and_reopen`、`vendor_parameters_respect_controller_profile_network_access`、`aliases_cannot_advertise_int_setpoints_for_real_io` | 通过。切换运行模式后客户端须核对 Data_Type |
| V1 §7-3.6.6.2、§§5A-36.3.11、5A-39.3.2 | 气体选择器包含禁用值 0。稀疏实例按适用传感器分别枚举，拒绝重复和无效行 | `sparse_gas_selectors_match_the_sensor_and_instance_table`、`invalid_gas_tables_fail_before_output` | 通过 |
| V3 §§5-4.2.1–4、7-4 | 出厂地址 63、125 kbit/s 和 STC 在线设置分离。拨码、BOI 可写性及速率选项由产品描述符给出 | `factory_network_defaults_are_independent_of_the_test_session`、`mixed_switch_setting_mechanisms_and_rs01_assemblies` | 通过。拨码和存储能力需产品确认 |
| V3 §§7-7–9，V1 §§7-3.6.7、7-3.6.9–18、7-3.7 | 当前使用固定 IO_Info 和 EnumN。无选择器切换布局、参数对象枚举字符串服务、模块化机架、路由或国际化声明 | `write_eds_body`、`write_standard_param` | 可选或条件项未启用 |
| CT31.5-DN 模板 | 工具头部使用既有 3.40 标识。对象列表、显式分片标志、默认路径、连接可写项、确认对象与设备能力联动 | `emfc_full_profile_stc_matches_ct31_5_rules_and_dpo_profile_039`、`stc_distinguishes_io_configuration_from_explicit_and_ack_access`、`ack_handler_is_advertised_for_event_support_even_with_optional_suppression` | 字段回归通过，实际 CT 导入和设备测试待实机 |
| CT31.5-DN 气体表 | 传感器 2、3 共用一个子类块，仅列公共禁用值 0。气体对象列出全部实际实例，EDS 单列各传感器选择项 | `sparse_gas_selectors_match_the_sensor_and_instance_table` | 工具限制 |
| 写入边界 | 校验失败不写出前缀。输出端报错时立即停止。带分配器的便捷接口与流式生成一致 | `validation_precedes_streaming_and_sink_errors_stop_both_writers`、`alloc_convenience_helpers_match_streaming_writers_byte_for_byte` | 通过 |

复测命令为 `cargo test -p devicenet-eds --all-features --locked` 与 `cargo test -p devicenet-eds --no-default-features --locked`。这些测试写入内存，未修改现场 EDS、STC 文件。
