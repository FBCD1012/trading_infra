# Path Risk V2 覆盖率、波动状态与 Future OOS 设计

## 目标

验证 Path Risk V2 的 M2/M3 上冲与下探分位数是否系统性过窄，并在不读取最终留出标签的前提下生成保守校准候选。历史结果只用于研究，不能替换当前线上模型；通过历史门禁后，候选必须进入独立 Future OOS。

## 非目标

- 不修改 M2/M3 的 UP/DOWN 结算概率。
- 不把 Binance 历史成交重建成不存在的 OBI、OFI 或撤单特征。
- 不因为覆盖不足而统一乘任意安全系数。
- 不修改已有 V1/V2 artifact、CSV、JSON 或 SQLite schema。

## 数据隔离

继续使用既有的时间顺序划分：60% training、20% selection、20% holdout，并在相邻区段之间保留 6 个完整十分钟窗口的 embargo。

- training：拟合 HAR/SHAR 尺度、线性/boosted 分位模型，并冻结波动状态边界。
- selection：选择模型，并拟合 conformal 残差修正。
- holdout：只做一次最终审计，禁止回写模型、状态边界或修正量。
- Future OOS：加载冻结候选，按事件到达顺序预测、等待结算并追加记录；禁止在线拟合。

## 覆盖率与尾部指标

对 M2/M3、上冲/下探和 P50/P80/P95 分别计算：

- 经验覆盖率：`mean(actual_excursion <= predicted_quantile)`。
- 覆盖误差：`empirical_coverage - nominal_coverage`。
- Pinball loss。
- 平均预测宽度与宽度中位数。
- 超限率与超限缺口：`max(actual - predicted, 0)`。
- 尾部低估均值、P90 和 P95。
- 固定 seed 的按日 moving-block bootstrap 95% 置信区间。

报告必须同时给出 raw、calibrated、阶段常数基线和可用时的 V1 对照，不允许只显示改善项。

## 波动状态

使用训练段中 HAR 预测的剩余波动尺度确定三档边界：训练分布的 33% 与 67% 分位数。每个后续样本只使用观察时可得特征产生的尺度预测，被划分为 low、medium 或 high。

状态边界对 M2/M3 分别冻结。selection、holdout 和 Future OOS 不得重新计算边界。跳跃比例、成交强度和波动率之波动只作为分层诊断字段，不额外制造小样本状态。

## 校准方法

采用 selection-only split conformal quantile correction。对每个阶段、方向、目标分位数和波动状态：

1. 计算 selection 残差 `r = actual - raw_prediction`。
2. 计算目标分位数对应的经验残差分位数作为状态修正量。
3. 小状态样本使用 `n / (n + 200)` 向同阶段、同方向、同分位数的全局修正收缩。
4. 校准预测为 `max(raw_prediction + correction, 0)`。
5. 最终投影到 `P50 <= P80 <= P95`，禁止分位数交叉。
6. high-vol 的 P95 correction 额外应用安全地板 `max(correction, 0)`：极端波动状态的最外层尾部只能保持或扩大 raw 路径范围，不允许为了平均 Pinball 向内收窄。

修正量、样本量、收缩权重和状态边界全部写入新 artifact，保证推理可复现。

## 历史门禁

校准候选只有同时满足以下条件，才可进入 Future OOS：

- M2/M3、上冲/下探的 P80 与 P95 点覆盖误差均不超过 `±5%`。
- 目标覆盖率位于按日 moving-block bootstrap 的 95% 覆盖率区间内。
- 聚合 Pinball 不比 raw V2 恶化超过 1%。
- high-vol 状态的 P95 尾部低估均值不得恶化。
- 校准模型继续胜过阶段常数基线。
- 产物保持 `actionable=false`，并明确记录所有未通过项。

P50 仅用于诊断和分布中心校准，不作为单独发布硬门禁。

## Future OOS

新增隔离的 Path Risk V2 coverage OOS 生命周期：预测、pending、结算、恢复、原子持久化和状态报告。每个事件记录 raw 与 calibrated 的六个路径分位数、冻结波动状态、真实上下 excursion、覆盖命中和尾部缺口。

正式研究验收至少要求：

- 1,000 个完整十分钟窗口。
- low、medium、high 均有样本，任一状态不得少于 100 个窗口。
- 相对阶段常数基线的聚合 Pinball 改善至少 10%；15% 视为强通过。
- P80/P95 覆盖误差继续处于 `±5%`。
- 无重复事件、恢复错误、schema 轮转或未来标签泄漏。

## 产物与兼容性

新增独立 artifact 与报告版本，不覆盖现有 V1/V2：

- `path_risk_v2_coverage_calibration_v1.json`
- `coverage_report_v1.json`
- `path_risk_v2_future_oos_v1.csv`
- `path_risk_v2_future_oos_state_v1.json`

已有模型与数据 schema 保持不变。所有 CLI 文案继续标记 `RESEARCH ONLY · NO TRADE · actionable=false`。
