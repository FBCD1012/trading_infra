# 修复后实际行情测试：2026-09-17

## 结论

约 13 分钟的隔离 Binance 公共行情测试完成，未启动正式 Path RAW、联合 OOS 或交易。已收盘口行在退出后全部进入 compact；五条流的断流检测、重连和 Trace 记录通过。**完整盘口分析仍有 282ms 采样长尾，不能宣称整体性能问题已经解决。**

证据目录：`/private/tmp/market-repaired-live-cV8373`。主要结果为 `report.json`、`trace_events.json`、`timing_samples.jsonl`、`health_samples.json`、`wall_health_samples.json`。临时目录并非永久归档，本文件保留关键结果和证据边界。

二进制 SHA256：`30c42c09b1afff2a4eb2750e9bfe7e2d25dfa1fee560f202e99646c89ca90f99`。

## 测试隔离与时间

- 北京时间约 18:22:08–18:35:08 观察，随后退出排空至 18:35:20。
- 独立配置、数据目录、会话及 Liquidity 端口 `127.0.0.1:56583`；终端 Trace 关闭。
- 仅使用本次测试的代理中继 `127.0.0.1:56582`，系统网络和其他进程不动。
- REST 使用本机共享网关及原有 IP 预算，没有为了测试重置预算或解除冷却。
- 本次拥有 gateway PID 99966、Liquidity PID 99967；测试结束后均已独立确认不存在，五条流及模块有 stopped 事件。
- 测试期间不并行编译或运行压力测试；另有一次 10 秒本机采样，其时间段从自然计算延迟统计剔除。

## 数据与归档

| 项目 | 实测 |
| --- | ---: |
| 原始 depth delta 行数 | 413,385 |
| compact 累计输入行数 | 413,385 |
| compact 秒桶数 | 755 |
| rejected_source_rows | 0 |
| late_source_rows | 0 |
| publish_failures | 0 |
| 秒桶跨度内无数据秒数 | 23 |

原始与 compact 行数精确一致；这是**已收到数据的对账**，不是交易所全量行情无缺失的证明。compact 当前小时保持 `.staging`，不能称为已压缩完成的 partition。

18:28:07–18:28:08 仅对本次 Liquidity 进程暂停约 1.501 秒，制造实际接收积压。3 个更新共 **83 行**源时间跨度超过 1 秒，均保留。18:28:08 秒桶含 232 行，并带 `delayed_source_rows` 标记；232 是整个桶的输入行数，不能当作晚到行数。研究质量标记未被抹除，不改变在线门禁。

23 个无数据秒桶中，8 个在人为断流恢复区间 18:24:09–18:24:16，其余 15 个散布于观察期。它们没有被伪造为零成交或填成健康数据。仅凭本次归档不能断定其他空桶是网络丢包、行情状态重同步、时间分桶或计算关联问题。

Wall topology XZ：735 帧；Wall lifecycle gzip：2,259 行。压缩校验、压缩/逻辑 SHA256、帧边界或 CSV 行数与 manifest 一致。

## 连接与恢复

18:24:09 开始关闭测试中继连接，18:24:14 恢复，故障持续 5 秒。

| 流 | 断流到恢复 | 中继恢复后重连 |
| --- | ---: | ---: |
| bookTicker | 7,300ms | 2,301ms |
| liquidation | 7,322ms | 2,322ms |
| aggTrade | 7,411ms | 2,412ms |
| futures | 7,507ms | 2,508ms |
| depth | 7,508ms | 2,509ms |

Trace 全部捕获 typed `unexpected_eof`、完整错误链、重连安排及 recovered；检测在注入后约 0–2ms。五条流恢复均在第 3 次尝试。观察期无其他 feed.degraded、heartbeat timeout 或 transport queue overflow。匹配 Pong：aggTrade 36 次，其余各 37 次。

该注入不是纯 WebSocket 故障：运行时配置的代理也用于向本机 REST 网关发请求的 reqwest client（`Proxy::all`）。18:24:09 有一次 OI 刷新 connection reset，保留最后有效点；18:25:09 下一次刷新成功，末态 OI healthy。网关仍可由不经过代理的诊断请求访问。不能把该次失败归因于 Binance 上游不可用。

## 延迟与未解决项

以下是 Trace 按模块采样后的**自然区间墙钟耗时**，不是每帧全量测量，也不是 CPU 时间。剔除故障及恢复观察区间、短暂停顿区间和本机采样区间；空值不补 0。

| 计算阶段 | 样本 | P50 | P95 | P99 | 最大 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 完整 depth analysis | 701 | 4ms | 11ms | 17ms | 282ms |
| Wall analysis | 701 | 3ms | 9ms | 16ms | 151ms |
| Wall publish | 701 | 0ms | 1ms | 3ms | 129ms |
| depth delta | 533 | 1ms | 4ms | 12ms | 48ms |

18:24:47 的同一帧 `depth:BTCUSDT:11580485398883`：

- 完整分析 282ms，包含 Wall 151ms 和 publish 129ms，三者不能累加成总耗时。
- Wall topology 143,246µs、candidates 5,496µs、lifecycle 2,250µs；买侧 1,787 档、卖侧 1,710 档；接收解码到计算开始约 1ms。
- 18:30:46 另有完整分析 143ms、Wall 100ms 的采样帧。
- 分析队列采样最大等待 281,973µs，dropped 最大 0、failed 始终 false；说明有排队长尾，不能说队列始终没有等待。

本机 native sample 的最大活跃路径包含候选构造和分位数计算，但采样没有覆盖上述 282ms 帧。系统当时存在内存压力及大量 swap；这是背景信息，**没有同帧 CPU/off-CPU 证据，不能据此确认根因或甩给系统调度**。

计算拒绝不能只数 `compute.rejected` 行：直接事件 2 条，另 8 条 error_summary 报告抑制了 28 次拒绝。涉及启动期成交覆盖不可用、成交 frontier 超时和行为区间跨缺口。汇总事件的 reason 可能来自触发摘要的事件，不能据此给全部抑制项精确分类；尚未刷新的聚合计数未知。

## Trace、REST 与退出边界

- 完整读取 9,912 条 Trace，ERROR 0；这不表示没有 WARN 或拒绝。
- 两个 writer 最终 STOPPED、队列 0、critical drop 0、last_error/rotation_error 无，均生成 gzip 日志。
- Liquidity `dropped_debug_trace=70,680`；现有计数同时包含 DEBUG 限频、策略锁竞争及队列丢弃，不能将其全部解释为队列拥塞，也不能称全部 DEBUG 已保存。计算及心跳统计因此都是采样证据。
- 最后健康快照盘口 execution-grade、Wall warmed up、depth sequence continuous；600 秒波动率 ready 且实际 coverage=600 秒。
- 最后保存的网关探针在 18:33:41：测试 caller 请求 15 次、估算权重 73、429/418 均 0；没有冷却、请求队列 0。它不是最终退出时状态，也不是整个 IP 的全部历史请求统计。1200 是本机配置预算，不以此推断交易所实际限额。

原始测试 harness 在完成 owned-process shutdown 后，统计 `timing_v2` 时因空值与数字混合排序报错，**退出码为 1**。行情原始数据、健康采样、writer 状态和 Trace 都已落盘；通过离线 `recover_summary.py`、`analyze.py` 重建报告，没有重跑行情。未来汇总的空值过滤已修正，并以空值/混合值两个诊断检查验证。

受影响的未保存信息包括子进程精确退出码、最终网关状态、精确 monotonic 总时长、探针错误数组。报告将未知项保留为 null/显式缺失，不伪造为成功。末次记录 elapsed=779.628 秒，随后出现按计划停止生命周期事件。最终检查 16 项有肯定证据、harness clean exit 失败、子进程精确 clean exit 1 项无法验证；**不是全绿报告**。

后续优先采集长尾帧的 CPU/off-CPU、allocation 和 publish 子阶段证据，定位剩余长尾；另核对非注入区间的 15 个无数据秒桶。保持原始数据、质量标记及模型门禁不变。
