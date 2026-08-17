# M4 Post-Pair Ten-Minute：2026-08-17 首次真实数据训练审计

## 结论

本次结果拒绝发布。模型没有在封存留出集上胜过固定 `P(UP)=0.5`，开发阶段最终选中的还是 `M3Only`，不是联合模型。因此没有生成 `m4_post_pair_candidate_v1.json`，全部产物保持 `RESEARCH ONLY / NO TRADE / actionable=false`。

这次训练验证的是新目标：在 M2 与 M3 预测均产生后，以 M3 快照时刻 `T*` 的 BTC 价格作为新结算线，并预测 `T*+600s` 的方向。它与旧 M4 的 `T0+600s` 结算目标不同，指标不可直接横向混用。

## 可复现输入与命令

- 冻结 OOS 概率表：`/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2/m2_future_oos_events_v2.csv`
  - 1,412 数据行
  - SHA-256：`6678495de6ec3f8c0f7135121bde22bbd5f8a089314a4dabddf5e81bec33bb06`
- 十分钟定价样本：`/Users/dongqing/trading_system/logs/ten_minute_pricing_samples_v4.csv`
  - 7,918 数据行
  - SHA-256：`e6da1db4c9390ab1b0a5565f46ba0ccef98ab530cfd83b462d4c3a56ce8aee3b`
- 输出目录：`artifacts/research_runs/ten_minute_m4_post_pair_v1_20260817/`

```bash
target/release/trading_system ten-minute-m4 train-post-pair \
  --future-oos-events /Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2/m2_future_oos_events_v2.csv \
  --pricing-samples /Users/dongqing/trading_system/logs/ten_minute_pricing_samples_v4.csv \
  --output-dir artifacts/research_runs/ten_minute_m4_post_pair_v1_20260817 \
  --holdout-events 100
```

## 数据集审计

| 项目 | 结果 |
|---|---:|
| 输入 OOS 行 | 1,412 |
| 分组事件 | 507 |
| 因果可用独立事件 | 225 |
| 开发事件 | 125 |
| 封存留出事件 | 100 |
| 时间范围 | 2026-08-13 06:43:00Z ～ 2026-08-17 05:13:00Z |
| 数据集 SHA-256 | `f5414c1b0ab7cf7c3468dff535f8b3279e42386a69f1abd2132c802e75692df0` |

拒绝原因：目标结算价超过 5 秒容差 202 个事件、缺阶段概率 76 个、缺激活价格 3 个、平价结算 1 个。因此当前主要样本瓶颈不是原始 OOS 行数，而是新 `T*+600s` 标签与定价流的严格时间对齐。

开发集 UP 64/125；留出集 UP 55/100。总覆盖为 Asia 83、EU 88、US 54；低波动 211、中波动 14，没有高波动样本。留出集只有 2 个中波动事件，波动状态覆盖仍不足。

无泄漏检查通过：开发集最大目标时间为 `1786804380349`，封存留出最早激活时间为 `1786806180333`，相隔约 30 分钟；所有数据行、报告和模型均为 `actionable=false`。

## 开发阶段候选比较

每个结构下列出开发 OOF Log Loss 最低的 L2。注意：由于 125 个开发事件和最小训练窗 120 的组合，当前 OOF 仅有 1 折、5 个验证事件，结构选择极不稳定，不能据此认为 M3 单模型真实优于联合模型。

| 候选 | L2 | OOF样本 | Brier | Log Loss | AUC | ECE |
|---|---:|---:|---:|---:|---:|---:|
| M3 only | 0.10 | 5 | 0.265916 | 0.725000 | 0.000000 | 0.515585 |
| M2-Z + M3 | 0.10 | 5 | 0.297278 | 0.788423 | 0.000000 | 0.544329 |
| M2-Z only | 0.10 | 5 | 0.297292 | 0.788528 | 0.000000 | 0.544212 |
| M2-momentum + M3 | 0.10 | 5 | 0.305571 | 0.805239 | 0.000000 | 0.551826 |
| M2-momentum only | 0.10 | 5 | 0.305589 | 0.805289 | 0.000000 | 0.551823 |
| M2-Z + M3 + interaction | 0.10 | 5 | 0.306565 | 0.807436 | 0.000000 | 0.552639 |

## 封存留出结果

| 概率源 | 样本 | Brier | Log Loss | AUC | ECE | 校准截距 | 校准斜率 | 高置信样本 | 高置信错判率 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 选择模型：M3Only 重拟合 | 100 | 0.251511 | 0.696243 | 0.414747 | 0.059745 | 0.490917 | -5.050361 | 0 | 不适用 |
| 固定 0.5 | 100 | 0.250000 | 0.693147 | 0.500000 | 0.050000 | 0.200671 | 0.000000 | 0 | 不适用 |
| 原始 M2-Z | 100 | 0.281572 | 1.252906 | 0.456768 | 0.141698 | 2.035454 | 1.000000 | 9 | 55.6% |
| 原始 M2-momentum | 100 | 0.276000 | 1.105119 | 0.456566 | 0.124901 | 3.319439 | 1.000000 | 7 | 57.1% |
| 原始 M3 | 100 | 0.277915 | 0.796443 | 0.414747 | 0.133130 | -1.895101 | 2.404910 | 11 | 63.6% |

选择模型相对固定 0.5 的 Brier 恶化 `+0.001511`，Log Loss 恶化 `+0.003095`，AUC 低于随机排序基线。低 ECE 主要来自概率被压缩在 0.5 附近，不代表存在可交易优势。

正式阻断：

1. `selected_spec_is_not_joint`
2. `holdout_brier_not_better_than_fixed_half`
3. `holdout_log_loss_not_better_than_fixed_half`

## 研究模型身份与限制

为继续收集新目标下的前瞻证据，系统仍保存了不可执行的最佳研究模型：`M3Only`、225 个训练事件、训练截止 `1786944180302`、模型 SHA-256 `6d5b1b53c666cb18067063e690705a57bddcb2b7332774d25939536411707daa`。它不是发布候选，也不得作为实盘概率使用。

下一轮训练至少需要解决两点：增加严格对齐的 `T*+600s` 标签数量，使开发区间能形成多个有意义的时间折；增加中/高波动覆盖。当前不应通过放宽 5 秒结算容差、重用未来价格或反复查看同一留出集来美化指标。
