# Shock OOS 低质量样本隔离设计

## 目标

在不删除、不改写 V3/V6 原始账本的前提下，为 FailedRetest V6 建立可审计的训练合格视图，并修正 CLI 中“监督中断被显示为待结算”以及历史、实时进度粒度不一致的问题。

## 数据边界

- `episodes.jsonl`、`checkpoints.jsonl`、`settlements.jsonl`、`rejections.jsonl` 和 `quality_decisions.jsonl` 保持 append-only。
- 不修改 `failed_retest_oos.rs`，避免改变已经绑定到 V6 ledger identity 的 build SHA。
- 派生视图不是新的市场事实，也不替代原始账本；它只声明哪些既有记录允许进入联合训练。
- 历史重算始终标记为 reconstructed `TRADE_ONLY`，不得提升为实时 Wall 联合证据。

## 质量状态

每个 checkpoint 必须且只能落入以下一个状态：

1. `SETTLED_JOINT`：质量决定为 `QUALIFIED_JOINT`，且存在十分钟结算；允许进入联合训练候选集。
2. `SETTLED_TRADE_ONLY`：质量决定为 `TRADE_BASELINE_ONLY`，且存在十分钟结算；只允许进入成交基线研究。
3. `UNAVAILABLE`：错过结算、数据源范围结束或 `SUPERVISOR_QUALITY_INTERRUPTED`；永久禁止训练。
4. `PENDING`：尚未到十分钟结算时间，且没有终止事实；暂不训练。
5. `QUARANTINED`：质量决定明确为隔离、身份缺失、状态冲突或完整性等式失败；禁止训练并暴露原因。

优先级固定为身份/冲突隔离 → 已结算 → 不可用 → 待结算，禁止同一 checkpoint 同时属于多个状态。

## 派生训练视图

在 V6 输出目录原子写入 `training_selection_v1.json`：

- 固定协议 `shock_oos_training_selection.v1`；
- 绑定 V6 identity、阈值 SHA、候选模型 SHA 和构建 SHA；
- 记录每种质量状态的数量；
- 记录允许联合训练的 checkpoint ID；
- 记录对应的 episode ID、联合 episode 数和互不重叠十分钟数量；
- 记录排除数量和排除原因；
- `actionable=false`，仅供研究。

训练器以后必须从该视图取得允许 ID，并仍按 episode 分组、对重叠十分钟区间做 embargo。视图中的 checkpoint 数只是状态观测数，不是独立样本量。

## CLI 语义

- `V6历史重算` 和 `V6实时联合` 的主进度统一按已结算 episode 计数。
- 同行明确展示 checkpoint 数和独立十分钟数。
- `SUPERVISOR_QUALITY_INTERRUPTED` 计入“不可用/隔离”，不再计入“待结算”。
- `PENDING` 只表示仍可能在因果期限内完成结算的记录。
- V3 成交基线与 Wall 联合保持原有独立栏位；旧 rejection 重复行继续在汇总层按稳定身份去重，不改写历史文件。

## 失败与恢复

- 派生视图构建发现缺失质量决定、重复身份、未知结算引用或状态冲突时，写入失败并保持上一版完整视图，不输出部分文件。
- OOS 原始采集可以继续；训练视图失败必须进入 Trace/报告，但不能阻塞 Raw Tape。
- 重启后从原始账本确定性重建，输出内容除生成时间外保持一致。

## 验证

- 测试监督中断归入 `UNAVAILABLE`，且不会进入 pending 或训练 ID。
- 测试 settled joint/trade-only、pending、deadline unavailable 和 quarantined 的互斥分类。
- 测试状态数量之和严格等于唯一 checkpoint 数。
- 测试联合 checkpoint → episode 去重与十分钟非重叠计数。
- 测试 CLI 历史、实时均按 episode 展示，并保留 checkpoint 与独立十分钟信息。
- 使用现有账本副本重建视图，验证原始文件 SHA 不变，且当前 29 个监督中断 checkpoint 不再显示为待结算。

