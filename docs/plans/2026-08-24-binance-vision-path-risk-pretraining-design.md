# Binance Vision Path Risk 历史预训练设计

## 目标

使用 Binance Public Data 的 BTCUSDT USD-M Futures `aggTrades` 归档，对现有十分钟 Path Risk 数学结构进行隔离的历史预训练。输出只用于研究和后续 Future OOS，不替换当前 Path Risk、Crowd Entry V5 或 V6 Joint Path artifact。

## 数据边界

- 数据源固定为 `https://data.binance.vision/data/futures/um/daily/aggTrades/BTCUSDT/`。
- 每个 ZIP 必须按同目录 `.CHECKSUM` 校验；训练 provenance 保存文件路径、日期和 SHA256。
- 使用现有 `ten_minute_binance_vision_replay.v1` 的 12,727 个严格十分钟事件作为窗口、T0、M2、M3 和结算边界来源。
- 从原始 `aggTrades` 重建 M2/M3 观察时点之后至 T0+600 秒的因果价格路径。
- 只重建成交价格和主动成交量可支持的事实，不生成撤单、挂单寿命、盘口真空或假挂单字段。
- 全部输出标记为 `source_quality=reconstructed`、`actionable=false`。

## 路径压缩

对每个 M2/M3 阶段，以观察价格为零点顺序扫描后续成交。仅保留产生新最大上涨或新最大下跌的记录点，并保留结算点。该压缩对以下训练目标无损：

- 最大上涨/下跌 bps；
- 最大上涨/下跌首次出现时间；
- 任意对称阈值下先触 UP、先触 DOWN 或均未触达；
- 上下障碍触达曲线。

重复时间戳按 aggregate trade ID 保持确定顺序。观察前数据只用于构建价格变化特征，观察后的数据只用于标签，禁止跨越时间边界。

## 特征与数学结构

保持 `ten-minute-path-risk-model.v1` 和现有 12 字段顺序，以便新 artifact 能接现有实时 Path Risk 输入：

- 可重建：10 秒、30 秒、60 秒、180 秒价格变化；
- 不可重建：CVD、flow decay、latency、orderbook age、churn、vacuum、VP delta，统一保存为缺失；
- 现有训练器为每个字段带 missing indicator，因此不可重建字段不会被伪造为零，也不会获得虚假盘口系数。

保持 M2=120 秒和 M3=180 秒两个独立头，继续拟合：MFE/MAE 分位数、极值时间分位数、障碍触达概率和 first-side 三分类概率。

## 训练与验证

- 严格时间顺序 60% 训练、20% L2 选择、20%历史封存留出；边界 embargo 为 6 个十分钟事件。
- 训练候选使用现有 L2 网格，不更改模型数学。
- 报告按 M2/M3 输出 pinball loss、常数基线、P50/P80/P95 coverage、first-side Brier/Log Loss、session/volatility coverage 和训练样本数。
- 模型状态只能是 `collecting_oos` 或 `research_rejected`，固定携带 `historical_reconstructed_not_future_oos` 阻断。
- 只有新模型在独立 Future OOS 中胜过当前冻结模型，才另行讨论替换。

## 产物与兼容性

新增研究命令 `ten-minute-path-risk pretrain-reconstructed`，输入现有 replay dataset 与其 manifest，输出到新建且不可覆盖的研究目录：

- `path_risk_reconstructed_v1.json`
- `training_report_v1.json`
- `dataset_manifest_v1.json`
- `source_manifest_v1.json`

不修改现有 CSV、JSON、SQLite schema，不修改实时启动脚本，不修改当前模型路径。

## 验收

- 错误协议、非 reconstructed 数据、缺失归档、checksum 不一致、事件重复、阶段缺失或路径越界必须 fail closed。
- 单元测试证明 record-extrema 压缩保持极值、极值时间和 first-side 标签。
- 时间切分无标签泄漏且输出 deterministic。
- 完成 90 天真实训练，并把结果与当前小样本 Path Risk 及常数基线并列报告。
- Python 聚焦测试、Rust 聚焦测试、格式检查和 workspace 测试通过后才提交训练结果。

