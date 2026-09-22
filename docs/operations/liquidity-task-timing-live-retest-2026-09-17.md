# 完整任务计时接入后的真实行情复测

## 结论

新增完整任务、四个增量子阶段、同区间线程 CPU 时间、当前任务年龄均已在真实行情中得到验证。捕获到 **4 次 ≥100ms 完整任务长尾**，最大 **145.583ms／CPU 6.785ms**。没有复现历史 476ms，但不能宣称长尾已修复。

本轮不是全绿：bookTicker 心跳超时一次并自动恢复，OI 刷新遭遇一次 502 后在最后健康采样中不新鲜，compact 有 11 个无行秒桶；生命周期归档未产出，本轮未验证它。

## 范围与身份

- 北京时间约 20:24:49–20:34:49，自然行情观察 600.190 秒；完成排空及报告于 20:34:52。
- 证据目录：`/private/tmp/market-task-timing-retest-1bgusT`。保留原始 report.json、timing_samples.jsonl、Trace gzip、归档及后处理 evaluated_report.json、timing_evidence.json。
- 二进制 SHA256：`75f87dec1e6ab618dcf63a78dcb4dc2f2b529e25f1c7271f86194a8142c28302`，先完成 release 编译，观测期间未运行编译或压力测试。
- 独立配置、运行根、session、代理中继及 Liquidity 服务端口；Trace 终端关闭。共享 REST 网关沿用原 IP 预算和冷却状态，不重置保护。
- 未启动正式 Path RAW、联合 OOS、训练或交易；未注入断网、暂停或 profiler。启动前未发现正式行情/研究进程。
- 仅创建测试 gateway PID 11063、Liquidity PID 11067，结束均退出码 0，无强杀；独立 ps 检查确认两者不存在。没有关闭其他进程。

## 完整任务长尾

以下 elapsed 与 CPU 分别包围同一任务体；排队单列。所有慢事件都为 `worker.task_slow` WARN，未依赖 DEBUG 秒级采样。任务为有序工作线程中的计算闭包，不是 WebSocket 摄取或网络延迟。

| 北京时间结束 | 任务 ID／类型 | 任务经过 | 同区间 CPU | 入队等待 |
| --- | --- | ---: | ---: | ---: |
| 20:31:52.456 | 23015／depth | 145.583ms | 6.785ms | 2.698ms |
| 20:32:58.093 | 26680／depth | 123.963ms | 7.398ms | 26.489ms |
| 20:33:43.316 | 29453／trade | 142.488ms | 9.442ms | 0.022ms |
| 20:33:43.475 | 29456／depth | 114.934ms | 3.572ms | 2.277ms |

这些读数支持“多数经过时间不是该线程 CPU 执行时间”，但不能区分调度暂停、分配器等待、缺页或锁等待。不能只凭 CPU 少就认定某一原因。trade 任务还可能执行 tick/归因，不把它称为单笔成交解析耗时。

467 份队列快照中，44 次采到 active_task；最大 age_us=74,526。任务 26680 执行中被采到此年龄，完成后又有同 task_id 的慢 WARN，证明当前年龄与结束计时可关联。max_task 保留了任务 23015，没有被后续快速任务抹掉。队列摘要观察到 dropped=0、failed=false、高水位 404；最后 queued=1 是退出前采样，不是排空后计数。正常 join/退出及 writer 排空另有证据。

## 四个增量子阶段

513 条有测量字段的增量终止事件全部满足协议；以下为 DEBUG 采样统计，不代表每个增量或每个任务都被记录，阶段最大值也不一定来自同一帧。

| 阶段 | 经过时间 P95 | 最大经过时间 |
| --- | ---: | ---: |
| row_build | 5.676ms | 26.614ms |
| behavior_windows | 0.295ms | 8.050ms |
| recorder_enqueue | 0.006ms | 0.068ms |
| behavior_publish | 0.002ms | 0.031ms |

完整增量计时 P95 5.769ms、P99 13.790ms、最大 26.703ms；CPU 字段在这 513 条测量中均可用，没有补零。没有 compute.slow 增量事件。没有证据表明本轮行为发布或 recorder 入队发生历史 476ms 阻塞。

完整任务慢 WARN 有 task_id，但未带底层 observation/event_id；对应科学计算的 DEBUG 事件仍可能被秒级采样抑制。因此**不能将邻近时间的增量事件强行对应到上述 4 个完整任务，也不能给它们完整的子阶段归因**。下一次诊断应保留慢任务的科学阶段快照和底层事件身份，而不是先宣布根因或增加线程。

另有共用 event_id `depth:BTCUSDT:11581170145813` 的 depth_analysis／Wall 样本：前者记录 86ms／CPU 4.056ms，后者记录 83ms／CPU 3.497ms，其中 candidates_us=76,872、topology_us=5,994。这将该帧的主要经过时间定位到候选识别区间，但仍没有具体等待源证明。它们发生在完整任务 85.485ms 的附近；worker 缺少 observation_id，不能把相邻记录当作严格身份关联。

## 连接、质量与持久化

- 五条流都有 connected、matched Pong、stopped。bookTicker 在 20:31:03 主动 Ping 18 等待约 10 秒未匹配 Pong，记录 timeout → degraded → reconnect_scheduled → recovered，恢复 1,753ms。超时当时 last_business_age_ms=last_frame_age_ms=32，所以不能直接说网络整体中断；交易所、代理或本机匹配环节尚未确认。
- 20:33:50 OI 刷新返回本地网关 502，保留旧点；Trace 有 WARN。最后 OI age=120,639ms、不新鲜、availability=unavailable，不能用其他行情 execution-grade=true 掩盖此问题。
- 1,161 份 HTTP 快照；4 次探针错误均在启动的 0–0.521 秒内。最后盘口 execution-grade=true、序列连续，Wall 已预热。600 秒波动率实际 coverage=595 秒，不说满覆盖。
- 原始 depth delta 994,879 行，compact input_row_count 合计 994,879；late/rejected/publish failure 均为 0。11 个无行秒桶在原始数据也没有行，原因仍待区分，不把“已收到并写入的行对账一致”解释为整个交易所行情全量无缺失。
- topology 归档校验 134 帧，压缩和逻辑 SHA256、帧边界均一致。未产出 lifecycle 归档，因此该项覆盖不足，不是已证明归档损坏或已验证无损。
- 直接 compute.rejected 2 条（BEHAVIOR_INTERVAL_CROSSES_GAP），错误摘要另外报告 suppressed_count=20；不把直接事件数说成实际全部拒绝次数。
- 测试 caller 上游请求 11 次、估算权重 31、418/429=0。这不是整个 IP 的用量或交易所限额。
- 8,570 条 Trace，ERROR=0，但上述 WARN/拒绝仍存在。两个 writer STOPPED、queued=0、critical drop=0、无写入/轮转错误，gzip 可读。Liquidity dropped_debug_trace=61,338 包含采样与竞争/丢弃，不等于丢了这些条行情，也不能全部解释为 writer 拥塞。

本轮完成的是自然行情诊断验证，不是长期稳定性证明或历史根因修复。主要生产代码和业务协议未在复测中修改。

## 后续根因检查：已确认的阻塞点与证据限制

后续只读检查时，以上 `/private/tmp` 原始测试目录已不存在；未找到项目 logs/artifacts 中的副本。此报告与之前工具输出保留历史测量摘要，但不能替代原始逐帧证据，也不能继续声称原始目录当前可访问。消失原因未确认，没有在此轮执行删除操作。

确认的代码等待点：`StorageMaintenance::enqueue` 在入队之前调用 `schedule.lock()`，入队后也可能调用 `stats.lock()`。`complete_delta` 在完成增量测量并发出 observer 终止事件后，仍在同一计算任务中调用该 enqueue。因此这些等待计入完整任务，而不计入四个增量子阶段。

离线受控验证直接 include 当前 storage_maintenance.rs 原实现，另一个线程人为持有 schedule 锁 150ms。实际 enqueue 经过 **150,456μs**，同区间线程 CPU **34μs**，断言通过。没有连接交易所、启动行情服务或修改生产实现。

该验证证明“维护入队会同步等待锁”和“四阶段观测遗漏该边界”，不证明历史四次长尾就等待了此锁。报告中的候选识别慢帧同样不能归给维护锁。要确认自然长尾根因，需要在同一 task/event 身份下测实际锁获得耗时及锁外阶段，并取得重叠区间的线程执行/等待证据。仅重复现有整任务墙钟/CPU 测试无法完成这种归因。
