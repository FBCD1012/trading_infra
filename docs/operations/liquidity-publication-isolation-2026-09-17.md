# Liquidity 计算与发布隔离验证 · 2026-09-17

## 结论与范围

本轮在现有有序计算线程之外增加有界、有序的 Wall 发布线程。生命周期投影、序列化、归档入队、广播、watch 替换和旧快照释放移到发布线程；模型算法、行情接入协议、训练数据结构及公共 watch 类型未改动。

这消除了慢发布对后续科学计算的直接队头阻塞，不代表此前实盘计算阶段的偶发停顿已经解决。未启动正式采集、未切换在线模型、未停止用户已有进程，也未提交或推送代码。

## 回归证据

- `slow_wall_publication_does_not_block_ordered_analysis` 使用真实 watch 读锁持有 300ms，同时提交真实盘口计算和下一分析任务。修改前该测试失败，下一任务在 150ms 内不能推进；修改后 release 测试下一任务在 **1.356083ms** 内推进，早于锁释放。这是受控阻塞试验，不是市场延迟分位数。
- 审查额外发现失败回调仍会修改同一个 watch。新增 `full_publication_queue_cannot_block_analysis_recovery_on_a_reader` 组合测试：读锁阻塞发布 → 发布队列填满 → 原子失效 → 新代计算恢复。旧回调产生 `Err(Timeout)`；移除回调中的输出锁后通过。API 和 driver 行为读取仍检查 `AnalysisValidity`，没有放宽数据门禁。
- 发布测试覆盖 FIFO 生命周期转换、排队旧代拒绝、溢出失效及恢复、发布 panic、过期失败不得污染新代、正常 drain。
- 注入线程创建失败，验证状态 finalization、已启动下游 drain，以及上游/维护任务 abort 后 await 回收。只读复审报告的两个 P2 均已修复并复审通过。

## Release 离线压力结果

7 项专用压力测试全部通过；不依赖真实网络，测量时没有同时运行本轮编译任务。

深盘口场景开启 Wall，处理 50 帧、每侧 6,000 档、12,800 笔成交，保留 50 个 Wall 历史，分析任务丢弃数 0、失败状态 false。

| 指标 | P50 | P95 | P99 / 最大 |
|---|---:|---:|---:|
| 计算及发布入队 | 4.469667ms | 5.980250ms | 6.571333ms |
| 分析队列等待 | 0.027916ms | 0.094125ms | 0.199208ms |
| 成交任务提交 | 0.000083ms | 0.000167ms | P99 0.000542ms / 最大 0.125958ms |

其余压力场景涵盖 REST 重同步等待时其他消息推进、Trace JSONL 入队/读回/压缩、三条行情流快照与 JSON、拓扑滑动计算等价性、真实 recorder 持续输入与 drain、生产容量队列在写入停顿时 fail-closed。各场景的无丢弃结论仅限该次测试，不保证实盘永不拥塞。

## 新观测字段与边界

- 深度分析与 Wall 计算：`thread_cpu_us`。
- 拓扑子阶段：`phases.topology_us` 与 `phases.topology_cpu_us`。
- 发布：`queue_wait_us`、`source_generation`、`thread_cpu_us`，以及 `publish_phases` 下的统计读取、生命周期投影、快照 clone、序列化、recorder 入队、广播、watch 替换、旧快照释放耗时。
- 使用 libc 的平台时钟读取当前线程 CPU 时间；跨线程、不支持时钟或读取失败时返回不可用/JSON null，不填 0。这些字段仅用于诊断，不参与训练、模型、陈旧度或交易门禁。
- `depth_analysis.v1` 的完成边界现在是**计算及发布入队**，不是外部实际交付。`liquidity.wall_lifecycle_publish` 单独记录发布执行耗时，发布队列等待另外记录，不能把这些耗时当成交易所或网络延迟，也不能直接相加当作端到端耗时（两个阶段可以重叠）。
- CPU 时间明显低于实际经过时间，可说明计时区间存在非执行时间；单凭这一对计时不能区分锁等待、调度暂停或缺页。需要与同一慢帧的阶段日志和系统采样共同判断。

## 安全契约及限制

发布队列容量 64，不合并生命周期事件。队列无法接纳任务时，对其 source generation 原子失效并记录拒绝；旧 generation 不能使新 generation 失效。恢复需要新代并且实际完成发布，不能仅凭计算完成宣布当前可用。

已经通过原子 admission 的 in-flight as-of 事实允许在 reset 后 drain；排队但未 admission 的旧代输出拒绝交付。原始订阅通知不是实时可用性许可，使用者应通过带代际与新鲜度检查的最新快照接口读取。

FIFO 保证覆盖 publication 队列与广播转换，不等于归档无损。原有 recorder 仍是独立有界队列，可以返回 `DroppedFull`，其 drop 计数仍需审计。长时间持锁的订阅者仍能阻塞发布线程及其 drain；此时计算线程应不受该发布锁影响，发布队列最终按溢出策略失效。

关停顺序：analysis drain → publication drain → depth recorder / shared Wall recorder finalization。线程创建失败也必须清理已移交资源；不会只丢弃 Tokio JoinHandle 而留下上游连接任务。

## 已执行验证

- Runtime 单元回归：785 通过、0 失败、7 默认跳过；上述 7 项另以 release 压力测试执行且全部通过。
- Infra compute 观测测试：6 通过（包括 CPU 时钟的休眠、跨线程和不可用行为）。
- 架构边界测试：168 通过。
- 发布隔离脚本测试：3 通过。
- Workspace 全 targets 编译检查、格式检查及本轮已跟踪文件空白检查通过。
- `trading_system` release 运行二进制构建通过；仅构建，没有启动或热替换已有进程。

未执行 workspace 全量测试，不能将以上验证表述为所有 crate 测试完成。真实行情重新验证尚待进行，特别是此前实盘 143ms 计算长尾，不能用本轮 50 帧合成压力结果替代。

此前实盘基线参见 [行情基础设施修复后实测](market-infrastructure-repaired-live-2026-09-17.md)。
