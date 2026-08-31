# 十分钟联合概率 V1 设计

## 目标

从严格因果的 Binance Vision 重建数据中，训练一个研究专用的十分钟终点方向联合概率模型。它在 M2/M3 的既有定价概率与 Path Risk V2 的两阶段预测路径之间学习映射，输出 `P(UP)`；不启用交易。

## 数据与边界

输入固定为本地已验证的 `path_v2_dataset_v1.json.gz`：12,727 个 BTCUSDT 十分钟窗口（2026-05-24 至 2026-08-21）。每个事件具有 M2、M3 因果观察特征、最终方向标签和路径训练所需的重建成交事实。

- M2/M3 概率必须由仅使用观察时点之前信息的冻结模型产生。历史评估中，每一条基础概率都来自早于该条窗口的走步前推基础模型，禁止套用训练到 2026-08-21 的现有 artifact。
- Path 特征必须来自路径模型在该观察时点的预测量：上下 P50/P80/P95、预测尺度、波动状态；历史评估同样采用走步前推 Path 模型，不得使用训练到该窗口之后的数据，且不得使用实际后续最大涨跌或结算标签作特征。
- 历史重建数据仅可用于预训练与时间留出评估；产物永久带 `historical_reconstructed_not_future_oos` 阻断。
- 现有 M2、M3、Path Risk artifact、CSV/JSON/SQLite 和实时启动脚本不覆盖。

## 模型

使用带 L2 正则的二元 Logistic 模型：

\[
\operatorname{logit}(P_{joint}(UP)) = \beta_0 + \beta_1\operatorname{logit}(P_{M2}) + \beta_2\operatorname{logit}(P_{M3}) + \beta_3 A_{M2} + \beta_4 A_{M3} + \beta_5 S_{M2} + \beta_6 S_{M3} + \beta_7 R
\]

其中 `A` 是预测上、下路径 P80 的有符号不对称度，`S` 是预测路径尺度的对数，`R` 是离散波动状态。M2/M3 同源相关性由正则化学习，而不是直接相乘。所有特征按训练折标准化；缺失值拒绝，不插值。

## 验证

外层按窗口时间顺序切分：60% 基础训练、20% 联合选择、20% 封存历史留出，边界 embargo 六个十分钟窗口。每个外层预测段的 M2/M3 与 Path 输入都由仅在此前基础训练段拟合的模型生成；联合器的标准化、L2 选择和系数只在联合选择段之前拟合。报告 M2、M3、简单相关性调整平均、联合模型四者在相同封存事件上的 Brier、Log Loss、AUC、ECE、校准截距/斜率、可靠性分箱及高置信错判率。

候选联合 artifact 只有在封存留出集同时改善 Brier 与 Log Loss 时产生；即便产生，也保持 `RESEARCH ONLY`，并要求后续至少 100 个真实完整联合 Future OOS 窗口才评估替换或校准。

## 实时接入

新增独立的 `ten-minute-joint-probability` 研究命令与专用输出目录。它仅读现有 joint-shadow 完整事件，验证四源时间身份后输出 `P(UP)`/`P(DOWN)`、模型状态和上游分解；缺一源或新鲜度失败时输出不可评估，不回退为人工权重。

## 验收

- 固定重放同一输入产生逐位确定的特征与概率。
- 故意把未来路径量注入特征时 fail closed。
- 时间切分、embargo、artifact cutoff 与样本 identity 全部可审计。
- 历史重建产物不被标为 Future OOS 或 actionable。
- 新模型仅在完整四源输入上推理；缺源不产生概率。
- `cargo fmt --check`、聚焦测试、workspace check/test 通过。
