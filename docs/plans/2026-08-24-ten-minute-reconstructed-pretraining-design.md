# 十分钟重建样本预训练设计

## 目标

仅使用已审计的 Binance Vision 90 天 `reconstructed` 数据，对现有 M2-Z、M2-Z+动量和 M3-distance 三个固定结构重新预训练。此次工作不读取精确 Future OOS 标签、不微调、不校准、不替换当前冻结模型，也不改变任何实时策略行为。

## 数据与协议

输入固定为 `ten_minute_binance_vision_replay.v1` 的 `reconstructed_dataset.json`。加载器必须验证：

- schema 和 `source_quality=reconstructed`；
- 事件、M2、M3 时间边界与数值字段完整；
- 每个事件恰好包含 M2/M3 两阶段；
- 标签为严格二元方向；
- 事件按结算时间唯一且递增；
- 输入文件 SHA256 写入模型协议身份。

重建事件转换为现有 `M2DatasetRow`，因此线上推理与训练继续共享同一套特征标准化、逻辑回归和 sigmoid 数学。不会把重建行伪装为 `microstructure.v3` 或 execution-grade。

## 拟合与评估

保持三个候选结构不变：

- M2-Z：`z_remaining`；
- M2-Z+动量：`z_remaining + price_change_60s_bps`；
- M3-distance：`distance_to_strike_bps`。

训练继续采用严格时间顺序的 60% 训练、20% L2 选择、20%封存历史留出，并在边界设置 6 个十分钟事件的 embargo。Walk-forward 使用 2,000 个初始事件、500 个事件一折，以适配约 12,727 个事件的规模；block bootstrap 仍以连续事件块评估相对 0.5 基线的 Brier 改善。

报告必须包含 Brier、Log Loss、AUC、ECE、校准截距/斜率、高置信样本与错判率、session/volatility coverage、所选 L2、训练系数和标准化参数。所有指标均明确标为 historical reconstructed，不得称为 Future OOS。

## 隔离与发布

新增研究命令 `ten-minute-m2 pretrain-reconstructed`。输出通过原子目录发布到新的显式目录，若目录已存在则拒绝覆盖。目录包含三个不可执行模型、训练报告和输入 provenance manifest。

模型状态只能是 `collecting_oos` 或 `research_rejected`，并保留 `historical_discovery_not_sealed_oos` 阻断。当前 `logs/ten_minute_m2_future_oos_v2/models`、Future OOS 状态和实时启动脚本保持不变。

## 验收

- 加载器对错误 schema、错误质量、缺阶段、重复事件和非有限数值 fail closed。
- 训练切分严格因果且 deterministic。
- 输出目录不可覆盖，模型均不可执行。
- 90 天真实训练完成并报告三个候选的历史留出与 walk-forward 指标。
- Python replay 测试、聚焦 Rust 测试、workspace check/test 全部通过。
