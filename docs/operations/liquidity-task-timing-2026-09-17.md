# Liquidity 完整任务与增量归因计时

## 范围

这是诊断补齐，不是对历史 476ms 长尾根因的确认或修复。没有更改模型、业务数据协议、代际准入、队列容量或新鲜度门禁；没有启动或重启正式采集。

时间单位统一为微秒。`wall_us` 使用 `Instant`，`thread_cpu_us` 使用同一线程的 CPU 时钟；二者包围相同业务区间，但读时钟有微小偏差。差值不能直接解释为锁等待，也不能区分调度暂停、缺页与其他非 CPU 等待。CPU 读取失败或跨线程读取时为 `null`，真实零值仍为 `0`。

## 完整工作任务

有序 analysis worker 测量实际任务闭包，包括其中的 `depth`、`trade`、恢复成交和 `tick/complete_delta`。排队、代际重置、任务后的诊断日志和退出 finalizer 不计入任务体。`queue_wait_us` 单列，并不等于交易所网络延迟。

快照通过现有 `liquidity.analysis.queue_state` 的 `fields.metrics` 提供。该字段维持现有 JSON 字符串形状，读取时需解析一次。默认 DEBUG 开启；关闭 DEBUG 或过滤此 target 时不会落盘这些周期快照。没有增加终端输出或新的服务。

- `worker`、`worker_instance_id`：工作线程名称和本进程内实例身份，结合事件的 run_id 使用。
- `active_task`：当前任务的 task_id、kind、epoch、queue_wait_us、age_us，或无任务时 `null`。
- `age_clock=monotonic`：执行中的任务年龄，不包含排队，也不是当前线程 CPU 读数。
- `last_completed_task`：最近结束任务的 wall_us、thread_cpu_us、身份和 completed/panicked 结果。
- `max_task`：本 worker 实例内最长任务，不会被后续短任务覆盖。
- `task_snapshot_available=false`：有限次读取遇到记录更新，不编造或混合两个任务的数据。此时 null 不代表空闲。

旧的 `compute_us`、`queue_wait_us` 等字段保留。panic 清除 active 并保留诊断结果；业务输出仍按既有逻辑失效。

## 四个增量子阶段

`liquidity-depth-delta` 的完成、拒绝及慢事件含 `fields.quality.timing`（完整增量区间）和 `fields.quality.phases`：

| 字段 | 实际测量区间 |
| --- | --- |
| row_build | 调用真实 exchange-time 增量行构建函数 |
| behavior_windows | 行为窗口累积、过滤、最新快照构建和克隆 |
| recorder_enqueue | 实际调用 recorder.try_record 的时间，不是磁盘写完时间 |
| behavior_publish | 实际调用 behavior watch.send_replace 的时间 |

每个已执行阶段包含 wall_us 和 thread_cpu_us。过期 generation 未获准执行的入队/发布阶段为 `null`；空增量且没有行为行时未调用 recorder，入队阶段也为 `null`。`recorder_accepted=false` 表示真实尝试但未接收，不与“没有尝试”混淆。

完整增量区间不包含等待成交覆盖的 pending/frontier 时间，也不包含随后安排存储维护及 observer 终止事件输出；这些属于不同边界。四阶段之和可能小于完整增量耗时，完整任务体还可能大于增量耗时。旧 depth_analysis 事件没有被改成新的计时语义。

## 慢事件查询

大于等于 100ms 的任务产生 `worker.task_slow`，增量计算产生 `compute.slow`。两者为 WARN，带唯一任务/操作身份，不依赖 DEBUG 开关、秒级采样或相同错误聚合。正常任务摘要在 worker 内最多每秒一次，避免逐笔先构造日志再丢弃。

writer 仍然有界且非阻塞，极端拥塞可能丢弃并计数，不能保证诊断事件绝不丢失。

在项目根目录使用已构建的 CLI 按需查询；不需要常驻终端 follow：

```bash
./target/release/trading_system trace query --event-code worker.task_slow --json
./target/release/trading_system trace query --module liquidity-depth-delta --event-code compute.slow --json
./target/release/trading_system trace query --event-code liquidity.analysis.queue_state --json
```

可再添加 `--session`、`--run`、`--since`、`--until` 和 `--event` 缩小范围。worker 慢事件沿用 `trading_runtime::liquidity_analysis_worker` target，不改变原有过滤配置。

## 验证与限制

- Runtime 单元测试：793 通过，7 项 opt-in 压力测试默认忽略。
- Infra observability 单元：16 通过；协议集成：15 通过；测量事件集成：1 通过。
- Runtime 真实 JSONL 诊断集成：4 通过。
- 架构边界：168 通过；analysis isolation 脚本：3 通过。
- Workspace all-target 编译检查、格式和 diff 空白检查通过；未跑 workspace 所有测试或长时间在线 soak。
- 受控发布阻塞约 150ms：发布阶段达到慢阈值，其他阶段独立计时；执行中年龄可见，结束后 active 清除。
- 验证显式 CPU null、真实零值、同名 worker 身份独立、空入队阶段、过期代际拒绝和最大耗时保留。
- 验证并修复 DEBUG 关闭时 typed observer 仍被 subscriber filter 放行的问题。

离线压力首轮 6/7 通过，持续 recorder 写入触发其既有失败保护；单独复测 60,000 笔、60,600 条命令全部完成，零丢弃。首轮确切原因未确定，不能将单独通过当作整组或长期稳定证明。首轮分析 worker：每侧 6,000 档、12,800 笔成交、50 帧，完整任务最大约 15.8ms，同区间 CPU 约 9.2ms，未复现历史 476ms。

同一代码整组第二轮 7/7 通过。分析 worker 完整任务最大 9,944μs、同区间 CPU 8,491μs，分析队列未丢弃；持续 recorder 60,000 笔和 60,600 条命令全部完成，采样队列峰值 1,718，零丢弃。Trace 小队列压力刻意提交 50,000 条 DEBUG，38,755 条接收并回读、11,245 条计数丢弃、critical 丢弃 0。此场景绕过正常秒级采样，不能把它当作业务日志推荐速率。保留首轮失败事实，第二轮通过不解释首轮失败原因。

这些是离线组件/组合测试，不是完整在线 driver 测试，也没有建立新增诊断开销低于 1% 的受控基线。运行中的旧进程不会自动获得新增指标；须重新编译相关二进制并在用户指定的下一轮复测中启用。
