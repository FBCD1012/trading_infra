# Path-Shape 路径覆盖结算语义修复设计

## 目标

修正独立 Path-Shape OOS 的结算语义与持久化审计，避免把“真实路径落在预测 P80 包络内”误读为“模型准确命中真实波动幅度”。保留现有 v1 原始结算文件，新增自包含的 v2 覆盖结算文件，并让终端使用同一套语义。不修改预测、路径极值计算或 M2/M3。

## 已确认根因

Path-Shape 结算中的 `max_up_bps` 和 `max_down_bps` 计算正确。以 2026-08-16 21:20→21:30 窗口为例，120 秒与 180 秒观测价均为 63040.9，后续最高价为 63040.9、最低价为 63040.0，因而真实最大上行是 0.00bps、最大下行是 0.1428bps。

误导来自两个边界：

- 展示层把双侧真实极值都不超过对应 P80 称为 `HIT`，任一侧超过称为 `MISS`。这只是路径包络覆盖判定，不是方向命中，也不是幅度预测准确度。
- `path_risk_settlements_v1.csv` 只持久化真实极值和覆盖布尔数组，必须与预测文件联表才能还原当时使用的分位数，单行不能自证覆盖结论。

预测区间偏宽时会产生很高的 `HIT` 比例，因此终端和持久化文件都必须明确记录“覆盖而非准确度”。

## 方案比较

1. 仅把终端 `HIT/MISS` 改名。改动最小，但持久化审计仍不完整。
2. 直接扩展 v1 CSV。单文件直观，但会破坏既有 append-only schema 和下游读取。
3. 保留 v1，新增自包含 v2 覆盖结算，并同步修正终端。兼容旧数据、可自动回填、审计最清楚。

采用方案 3。终端保持紧凑，不额外显示误差倍数。

## 持久化契约

新增 append-only 文件：

```text
path_risk_coverage_settlements_v2.csv
```

每个已结算阶段一行，并记录：

- `schema_version=ten-minute-path-risk-coverage-settlement.v2`
- 窗口 ID、阶段、观测计划时间、预测时间、观测快照时间与观测 ID
- 观测价、固定结算时间
- 冻结预测的上下行 P50/P80/P95
- 真实最大上行/下行与各自发生偏移
- 稳定英文枚举 `p80_coverage_status=within_p80|breached_p80`
- 稳定英文枚举 `p80_breach_sides=none|upper|lower|both`
- 上下分档 `within_p50|within_p80|within_p95|outside_p95`
- `interpretation=coverage_not_accuracy`
- `actionable=false`

原有 `path_risk_settlements_v1.csv` 保持原 schema 和追加行为。v2 文件以 `window_id + phase` 为幂等键；首次上线时从已有运行时事件中的冻结预测和结算自动回填全部可评估历史阶段，随后只追加新阶段。不可评估阶段没有真实路径，不写入伪造的 v2 结算行，原因继续保留在运行状态与终端。

## 输出契约

双侧均未超过预测 P80：

```text
[路径覆盖结算] 120秒=P80内 | 实际上/下=0.00/0.14bps | 分档=P50内/P50内 || 180秒=P80内 | 实际上/下=0.00/0.14bps | 分档=P50内/P50内
```

仅上侧突破 P80：

```text
[路径覆盖结算] 120秒=突破P80(上) | 实际上/下=9.00/5.00bps | 分档=P95内/P80内 || ...
```

仅下侧突破显示 `突破P80(下)`；双侧均突破显示 `突破P80(上/下)`。阶段缺失合格预测时继续显示 `不可评估(<reason>)`。

## 语义边界

- `P80内` 只表示真实路径被该阶段的双侧 P80 包络覆盖。
- `突破P80` 只表示对应侧真实极值超过预测 P80。
- `分档` 描述真实极值落在 P50/P80/P95 的哪一层，不声称模型命中幅度。
- 不改变终端中的预测分位数，也不回写历史结算记录。
- 不改变 `actionable=false` 和 `RESEARCH ONLY / NO TRADE` 状态。

## 数据流

Rust PathRisk future-OOS 更新器已经同时持有冻结预测分布和对应真实结算。写入 v1 后，同一更新周期从这些事件派生 v2 自包含行。覆盖状态、突破侧和分档在 Rust 持久化边界计算；Python 终端按同一阈值语义渲染中文，测试固定两端输出契约。

## 实现范围

- 修改 `src/research/ten_minute_path_risk/future_oos.rs`：新增 v2 常量、派生逻辑、幂等追加和自动历史回填。
- 修改对应 Rust 测试：验证 v2 schema、自包含预测与实际值、覆盖枚举、单侧/双侧突破、幂等追加和 v1 兼容。
- 修改 `scripts/lib/ten_minute_path_risk_dashboard.py`：替换 P80 判定用语、突破侧和结算标题。
- 修改 `scripts/tests/test_ten_minute_path_risk_dashboard.py`：覆盖包络内、单侧突破、不可评估以及禁止旧 `HIT/MISS` 词汇。
- 不修改模型推断、路径极值计算、启动器、cursor schema 或 M2/M3。

## 验证

- Rust 与 Python 都先写失败测试并确认旧行为不满足新契约。
- 验证已有运行状态能自动生成完整 v2 历史行，重复更新不重复追加。
- 运行 Path-Shape 渲染器单元测试。
- 运行两个独立 Path-Shape 启动器测试。
- 运行 Rust 启动脚本契约测试、格式检查、全量测试和 `git diff --check`。
