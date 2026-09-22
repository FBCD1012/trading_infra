# 实际行情 Delay 测试

## 范围

2026-09-17 北京时间约 22:48:24–22:53:24，真实 Binance BTCUSDT 公开行情观测 300.236 秒。目的为测本机摄取、排队、分析与发布延迟，不测试模型准确率，不启动正式 RAW、OOS、训练或交易。

使用现有 release trading_system，SHA256 `75f87dec1e6ab618dcf63a78dcb4dc2f2b529e25f1c7271f86194a8142c28302`。生产 config.yaml 只读，工作目录、运行根、日志与数据写入独立目录；不更改门禁、优先级或线程数量，不运行 profiler、合成压力或编译。使用既有本机 7897 代理。

隔离行情服务监听 127.0.0.1:58088，PID 7560；共享 REST 网关 PID 7557，保留规范位置的 IP 预算与冷却持久状态，未重置保护。启动前未发现正式行情或研究进程。两者均由本测试创建并拥有，结束退出码 0，forced=false；独立 ps 查询确认均不存在。没有关闭其他服务。

证据目录：`logs/diagnostics/market-delay-6eQCe6/`，含 report.json、summary.json、timing_samples.jsonl、原始统一 Trace 与测试日志。证据留在项目内，不使用会消失的临时目录。

## 摄取处理与入站排队

594 份约 500ms HTTP 快照，采样期间请求错误为 0。按各 feed.local_received_at 去重并要求 processing_latency_us 有效；不是逐消息全量分布。源事件年龄、接收年龄不作单笔处理延迟。0ms 是毫秒精度，不是绝对无等待。

| 流 | 有效去重快照 | 处理 P99 | 处理最大 | 入站排队 P99／最大 |
| --- | ---: | ---: | ---: | ---: |
| depth | 592 | 1.620ms | 4.687ms | 0／17ms |
| aggTrade | 544 | 0.052ms | 2.750ms | 0／1ms |
| bookTicker | 590 | 0.001ms | 0.001ms | 0／1ms |

处理耗时使用既有单调时钟摄取计时，不包含已移出摄取线程的盘口科学计算。queue_delay_ms 使用本机接收与消费时间并检查时钟有效性；不能把跨交易所/本机的时钟差直接认定为网络耗时。本轮没有采集 liquidation 或 futures 的逐消息处理分布，不把三条流结论推广到五条流。

## 分析与发布

DEBUG 科学计算事件仍采样，下面是各模块独立分布，不是同一帧的完整阶段链，不能相加各模块 P99 或最大值。

| 科学模块 | 采样完成事件 | P99 | 最大 |
| --- | ---: | ---: | ---: |
| depth_analysis | 286 | 14.00ms | 20ms |
| Wall analysis | 286 | 13.15ms | 20ms |
| depth_delta | 246 | 8.00ms | 10ms |
| Wall publish | 286 | 1.00ms | 1ms |

完整任务另由 worker.max_task 留存，不被后续短任务覆盖：

- 分析 worker_instance_id=2，task_id=817、epoch=2、kind=trade：wall_us=89,595，thread_cpu_us=1,300，queue_wait_us=1,314，结果 completed。trade 闭包包含 trade 与 tick/差分归因，不能称为“单笔成交解析耗时 89ms”。
- 独立发布 worker_instance_id=1，task_id=2758、epoch=2、kind=other：wall_us=20,895，thread_cpu_us=214，queue_wait_us=993，结果 completed。
- 保留的最大值来自退出前的队列快照；最后关闭排空阶段不具备完整最大值 HTTP 采样，故不冒称进程生命周期中每项任务的精确全量最大值。
- worker.task_slow（阈值 ≥100ms）与 compute.slow 均未捕获。分析队列摘要采到等待最大 10,357μs，但不是全量排队最大；分析/发布摘要均 dropped=0、failed=false，高水位分别 81／2。

本轮可定位“非 CPU 的经过时间仍出现在完整分析任务和发布任务”，不能区分这两帧的实际锁等待、调度或其他系统等待。没有管理员 profiler 时间线；完整 task_id 尚缺对应底层 event_id，不能用相邻的采样科学事件给出伪造的阶段归因。也没有取得同一事件的接收→分析→发布全链路联合分布。

## 健康与限制

末次健康：orderbook Ready、高置信、execution-grade=true，OI healthy/fresh、最后请求成功；K 线缺口计数 0。1m/3m 波动率 ready，10m 窗口仅覆盖 300 秒、warming_up，五分钟测试不证明十分钟预热完毕。清算事件从未被观测到，不能宣称清算事件延迟已验证。

统一 Trace 计数 INFO 59、DEBUG 4423、WARN 7、ERROR 0。WARN/质量拒绝不能以 ERROR=0 掩盖。测试 caller 上游 REST 请求 8 次、估算权重 28、418/429=0，不代表整个 IP 的请求总数。网关报告 1200 为本地预算配置，不是本测试证明的交易所限额。

### 明确异常：bookTicker 传输接收队列溢出

北京时间 22:50:27.379，Trace 捕获 `feed.transport.queue_overflow`，queue_capacity=1024。随后同毫秒 `feed.degraded` 和 `feed.reconnect_scheduled`，错误类型 `receive_queue_overflow`、分类依据 `typed_transport`，error_chain 为接收队列溢出并使代际失效；backoff_ms=1000。22:50:28.941 recovered，outage_duration_ms=1562。

对应源码为 websocket_transport/heartbeat.rs 的 socket reader 对业务消息通道执行 sender.try_send，Full 分支产生类型化错误并结束本代连接。它不是分析/发布队列，也不是本轮已证明的交易所断网。分析/发布 dropped=0 不能掩盖此故障；正常已处理消息的快照样本会漏掉失效队列与断连期间，不能用低 P99 宣布该流连续无损。尚未证实是业务消费者停顿、接收任务调度不公平、代理积攒消息突发还是其他原因；不可凭溢出直接指定根因。

两个观测 writer 最终 STOPPED、健康、queued_events=0、critical_drop=0、无写入/轮转错误，gzip 在分析中实际解压成功。Liquidity dropped_debug_trace=30562 含采样与竞争/丢弃，不等于这些条行情丢失；不得全部当作拥塞丢弃。

结论：本轮**不能判定完全通过**。快照摄取没有复现数秒积压，也没有复现历史 400ms 长尾；完整任务仍有约 90ms 的分析长尾和约 21ms 的发布长尾，且明确发生一次本机 bookTicker 传输接收队列溢出及约 1.56 秒恢复。五分钟结果不是历史根因修复、逐消息无损或长期稳定性的证明。未修改生产业务代码。
