# Alpha 窗口单次触发与最新路径设计

## 目标

同一交易对、Alpha 规则、方向和对齐十分钟窗口只产生一个研究样本。首次命中的时间与入场价保持不变；窗口内每次扫描继续更新最新规则状态和价格路径；不同规则在同一时刻触发时分别保留。

## 状态所有权

`AlphaWindowEventTracker` 是触发生命周期的唯一事实来源：

- `triggered_now` 只包含本窗口首次命中的规则；
- `triggers` 保存本窗口全部已触发规则；
- `initial_candidate`、`triggered_at_ms`、`entry_price` 不可变；
- `latest_candidate`、`raw_match_now`、`raw_match_transitions`、最新阻断原因和价格路径持续更新。

`AlphaContextSampleCollector` 不再根据瞬时 `candidate.matched` 自行解除和重新武装规则。它只消费 `decision.alpha_triggered_now` 创建结算任务。

## 数据流

1. 每 500ms 计算全部 Alpha 原始条件。
2. 窗口状态规划引擎更新最新路径。
3. 本窗口第一次 `false -> true` 产生一次 `alpha_triggered_now`。
4. Alpha Paper 与 Alpha Context 都消费相同的首次触发集合。
5. 后续命中、未命中和再次命中只更新窗口路径，不创建新的样本。
6. 下一对齐十分钟窗口允许重新触发。

## 同时触发

唯一键为 `(symbol, window_start, rule_id, direction)`。因此同一时刻的不同规则、同一规则的不同方向都分别保留，并由窗口事件标记为单一、共振或冲突；不会只保留最高分规则。

## 兼容与失败处理

- 已经落盘的历史重复 CSV 不在运行时静默改写，避免破坏归档证据。
- 内核注册失败时只回滚本次采样器登记，不修改窗口触发事实。
- Legacy pending 状态继续可读取，但不再拥有触发重新武装权。
- 取消 MSR 专用 600 秒冷却；唯一窗口触发后它成为冗余补丁。

## 验证

- 窗口状态测试：首次命中、未命中、再次命中只产生一个 trigger，并保存最新 candidate。
- Alpha Context 测试：同一窗口 rebound 不生成第二个结算任务。
- 下一窗口测试：相同规则允许新样本。
- 同时规则测试：每条不同规则都创建自己的样本。

