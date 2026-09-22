# 发布隔离后真实行情复测 · 2026-09-17

## 结论

10 分钟隔离公共行情复测完成。连接、持久化对账和退出检查通过，但性能结论**不是全绿**：发布执行采样最大 5ms，计算侧仍有长尾，盘口变动归因阶段记录到 476ms。历史拓扑 143ms 慢帧没有在这轮采样里复现，不能据此宣布其根因已解决。

同帧拓扑计时已提供新证据：经过 28.955ms，而线程 CPU 时间为 2.564ms，说明该阶段含明显非执行耗时；仍不能单凭这对计时区分调度暂停、锁/分配器等待或缺页。

## 范围与证据

- 北京时间约 19:26:19–19:36:19，观察耗时 600.451 秒，排空与汇总完成于 19:36:29。
- 证据目录：`/private/tmp/market-publication-retest-9n5oyi`。原始 `report.json` 保持不变；`evaluated_report.json` 保存后处理与检查结果，另有原始采样、Trace gzip、压缩归档及 `native_sample.txt`。
- 运行二进制 SHA256：`b5d030ff1578dcc3d47b4fd58aa559dcdff130351db4eb5a5f6fd1727ed511ab`。
- 使用独立配置、会话、代理中继及 Liquidity 端口；终端 Trace 关闭。没有启动正式 Path RAW、联合 OOS、训练或交易，没有修改模型与质量门禁。
- 本次拥有 gateway PID 5803、Liquidity PID 5804；两者退出码均为 0，没有强杀，并通过独立进程检查确认不存在。没有停止其他进程。
- REST 使用共享网关现有 IP 状态与预算，不重置冷却。本测试 caller 上游请求 12 次，估算权重 32，418/429 均为 0；这不是全 IP 历史统计或交易所实际限额。
- 不注入断网、接收积压或人为进程暂停；测试期间没有运行编译或压力测试。

## 采样与系统分析边界

DEBUG 计算事件仍按模块/事件类型/交易对每秒采样，不能保证每个慢帧都被保存。共读取 8,182 条 Trace，ERROR 0；拒绝及 WARN 不能据此忽略。

本机只安装 CommandLineTools，`xctrace` 要求完整 Xcode，未能收集系统调度时间线。改用 20 秒、10ms 间隔的 native stack sample：UTC 11:32:54.587–11:33:14.967。自然计算统计剔除与该窗口前后 1 秒有重叠的事件区间。各主要计算/发布模块排除 21 条、engine snapshot 和 depth delta 各排除 18 条。

native sample 中发布线程 1,861/1,862 个采样点在等待输入，分析线程 1,774/1,862 个采样点在等待输入；活跃分析栈主要包含候选统计、邻近档位和分位数计算。等待输入是正常空闲，不是发布死锁证据。栈采样是聚合报告，没有覆盖下述自然长尾的同一时刻，不能用它确认这些慢帧的具体等待源。测试进程当时物理 footprint 约 34.9MiB、peak 35.0MiB，也不是全系统没有内存压力的证明。

## 自然区间计算与发布

下表是采样到的生命周期经过时间，CPU 时间另记；缺值不补 0。

| 阶段 | 样本 | P50 | P95 | P99 | 最大 |
|---|---:|---:|---:|---:|---:|
| 深度分析（计算及发布入队） | 550 | 4ms | 10ms | 15ms | 48ms |
| Wall 计算 | 550 | 4ms | 8ms | 14ms | 41ms |
| Wall 发布执行 | 550 | 0ms | 1ms | 1ms | 5ms |
| 盘口变动归因 depth delta | 391 | 1ms | 5ms | 13ms | 476ms |
| engine snapshot | 448 | 0ms | 2ms | 6ms | 54ms |

这些阶段可能嵌套或重叠，不能相加当作端到端延迟；也不是网络延迟。发布 5ms 不包含等待进入发布线程的队列时间。

队列摘要也是采样：分析等待 P95 2.539ms、最大 20.363ms；发布等待 P95 0.121ms、最大 17.177ms。观察到的两队列 dropped 均为 0、failed 均为 false。最后的队列摘要是退出前状态，queued=1，不是 drain 后最终队列计数；正常 join/退出与 writer 排空有独立证据。没有记录到 476ms 队列等待，不能据此否认归因阶段的 476ms 事件。

### 同帧长尾证据

北京时间 19:34:25，`depth:BTCUSDT:11580833863215`，买侧 4,662 档、卖侧 4,467 档：

- Wall 生命周期经过 41ms，记录的线程 CPU 时间 5.050ms。
- 拓扑经过 **28.955ms**，拓扑线程 CPU **2.564ms**，vacuum 本帧确实重新计算。
- candidates 经过 12.290ms；接收解码到计算开始记录为 0ms。
- 这将等待性质定位到拓扑计时区间，不能解释为单纯接收队列积压，也不能断言系统调度就是唯一原因。

北京时间 19:32:37，`depth:BTCUSDT:11580824938363`：深度分析经过 48ms、记录 CPU 3.412ms；其中 Wall 经过 40ms、记录 CPU 2.781ms，candidates 经过 36.678ms。CPU 与生命周期计时包围范围并非逐条指令完全一致，不能将两者相减当作精确锁等待时长。

### 新发现：归因 476ms 尚未分型

北京时间 19:32:37.653，`depth:BTCUSDT:11580824917016`，`liquidity.depth_delta` 完成事件记录 **476ms**、changed_rows=46。这发生在 profiler 窗口之前，不是该次 profiler 造成。

`complete_delta` 的观测从覆盖条件确认之后开始，不包含更早等待成交 frontier 的 pending 时间；它覆盖行构造、行为窗口计算、depth recorder 入队及 behavior watch 发布，不等于只测数值计算。该阶段目前缺少 CPU 时间和子阶段计时，不能认定 476ms 全是 CPU 计算、磁盘写入、watch 锁等待或系统调度。

特别注意：深度分析完成事件在 `tick/complete_delta` 之前产生，48ms 的“计算及发布入队”不能代表整个科学处理任务已经结束。下一轮应该在此处补齐完整任务边界，并拆分归因数学、行为窗口、录制入队和 behavior 发布计时后再复测；不能靠增加线程或放宽门禁直接下结论。

## 数据、连接与退出

- 五条流各记录 1 次 connected、29 次 matched Pong、1 次 stopped；没有记录 degraded/recovered、heartbeat timeout 或 transport queue overflow。
- 原始 depth delta **318,498 行**，compact 累计输入 **318,498 行**，已收到并进入原始 tape 的数据对账一致。late、rejected、publish failure 均为 0。
- compact 在秒桶跨度内仍有 **31 个无数据秒**，SLO 也记录 missing_seconds=31；原因没有在本轮确认，不能把行数对账一致解释为交易所行情全量无缺失，也不能伪造空桶。quality flags 没有给出这些空桶的具体原因。
- Wall topology XZ 校验 571 帧、lifecycle gzip 校验 950 行，压缩/逻辑 SHA256 与帧边界或 CSV 行数一致。这验证已写归档，并不保证独立有界 recorder 在任何情况下都不丢数据。
- 两个 writer 最终 STOPPED、队列 0、critical drop 0、last_error/rotation_error 无，均完成 gzip。Liquidity `dropped_debug_trace=59,623` 同时包含限频、策略锁竞争和队列丢弃，不能全部解释为拥塞。
- 直接 compute.rejected 1 条，摘要累计报告另 53 次 suppressed rejection；未还原每次拒绝的精确分类，不能只报告“仅拒绝 1 次”。
- 4 次 HTTP 探针错误均在启动的 0–0.526 秒内，服务尚未就绪；此后没有保存到探针错误。不能说启动即健康。
- 最后健康快照 execution-grade=true、Wall warmed up、深度序列连续，OI healthy。600 秒波动率报告 ready，但实际 coverage=595 秒，不表述为满 600 秒覆盖。

后处理检查 13 项通过，`no_natural_completed_stage_ge_100ms` 未通过。下一步优先补归因完整任务/CPU/子阶段证据，同时调查 31 个空桶；保留本轮数据、日志及失败性能结论，不能把系统描述为全部长尾已修复。

首次临时脚本启动曾因命名 `inspect.py` 与 Python 标准库冲突失败，发生在任何行情子进程创建之前；重命名后启动成功。此次实际行情 harness 和后处理均正常退出，未重写历史测试证据。
