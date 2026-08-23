# Binance Vision 十分钟历史重建训练集设计

## 目标

使用 Binance Vision 的 BTCUSDT USD-M 永续公开归档，构建与当前固定十分钟协议一致、严格因果、来源可审计的 M2/M3 历史重建训练集，并为 M4 生成同一事件的双阶段输入。现有 M2/M3/M4 Future OOS、模型文件和实时日志保持不变。

## 数据边界

第一阶段使用最近完整且与本地实时特征账本重叠的 7 个 UTC 自然日。输入包括：

- USD-M BTCUSDT `aggTrades`：窗口锚点、M2/M3 观察价格、60 秒动量、固定结算价和方向标签。
- USD-M BTCUSDT 1 分钟 K 线：按照实时实现复算 M0 剩余波动率。
- 本地 `m2_future_feature_ledger_v3.csv`：只用于重叠审计，不作为历史标签来源。

所有远端压缩包必须通过官方 `.CHECKSUM`；缺失、损坏、时间倒序、关键时刻无成交、结算延迟超过 5 秒、M2/M3 观察年龄超过 2 秒或 FLAT 的窗口均拒绝，不能填零或插值。

## 重建协议

每个 UTC 十分钟边界定义一个独立事件：

- `T0`：十分钟窗口开始。
- Strike：T0 后第一笔成交，延迟不超过 10 秒。
- M2：T0+120 秒之前最后一笔成交，年龄不超过 2 秒。
- M3：T0+180 秒之前最后一笔成交，年龄不超过 2 秒。
- Momentum：观察时点之前 60 秒的最后一笔因果成交价格变化。
- Settlement：T0+600 秒后第一笔成交，延迟不超过 5 秒。
- `actual_up`：Settlement 严格高于 Strike；相等为 FLAT 并拒绝。
- `distance_to_strike_bps`、`z_remaining` 和剩余波动率复用当前 Rust 公式与浮点顺序，并由黄金测试约束。

历史归档无法恢复实时盘口采样时钟和 execution-grade，因此输出质量固定为 `reconstructed`，不会生成伪造的 `microstructure.v3` 高质量行。

## 产物与隔离

每次运行创建独立、不可覆盖的研究目录：

```text
artifacts/research_runs/ten_minute_binance_vision_replay_<range>/
  manifest.json
  reconstructed_events.csv
  reconstructed_dataset.json
  overlap_audit.json
```

Manifest 保存日期范围、URL、归档 SHA256、协议版本、输入/接纳/拒绝计数、时间范围和拒绝原因。Dataset 保存成对的 M2/M3 特征、标签和 `reconstructed` 来源质量。

## 发布门槛

7 天重叠审计必须满足：

- 共同事件结算方向一致率 100%。
- 窗口、阶段和结算边界一致率 100%。
- Strike、M2/M3 价格、动量、剩余波动率和 Z 分别报告误差分布，不隐藏异常值。
- 不存在未来成交参与任何特征。
- 任何硬门槛失败都阻断 90 天扩展和训练。

审计通过后使用同一重放器扩展到 90 天；随后按照时间顺序分成训练、验证和封存留出段。历史重建样本只能改善训练，不得计入现有 Future OOS 发布门槛。

