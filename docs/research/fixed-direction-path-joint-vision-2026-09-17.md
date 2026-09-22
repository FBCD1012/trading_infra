# 固定 M2/M3 + 最新 Path：Vision 与本地 RAW 联合评估

结论：已用 Rust 完成实际联合层训练，保存参数、逐条预测和 Loss/AUC/Brier/ECE。路径交互能改变方向证据权重，但当前小样本诊断不能证明它优于无路径融合；校准后 Loss、Brier 劣化，不晋级、不部署。

## 输入及重建边界

冻结方向底座，没有重训：

- M2：`m2_z_only.v2-0afd268ceb6871dd5d5f7b12`。
- M3：`m3_distance_shadow.v2-67fd2c69c008a98ee60a89d1`。
- Path：`raw_path_rust_v1_20260917_02/model.json`，同样冻结。选参截止 `2026-09-14T19:40:00Z`。

本地 Path RAW 提供窗口身份、原始 strike、第2/3分钟因果特征及最终结算标签。未来路径标签不进入预测输入。Vision 只补充缺失的 T0 波动率锚点，不代替本地盘口、OI、强平等事实，也不能恢复旧模型实际在线输出日志。

下载官方 USD-M BTCUSDT 2026-09-14/15 的每日1分钟归档并核对官方 `.CHECKSUM`。2026-09-16 归档在本次检查时返回404，不用未来数据或其他市场替代。官方数据格式和校验说明：[Binance public data](https://github.com/binance/binance-public-data)。

重建算法仅使用 T0 之前已经闭合、连续的10根1分钟 K 线；9个 close-to-close 对数收益，以 bps 表示：

`vol_T0 = max(0.01, sqrt(sum(return_bps²)) × sqrt(600000/540000))`。

它沿用现有 Vision replay 的时间缩放公式，但不宣称等于旧 live loader 在起始10秒内取得的真实锚点。新 schema 为 `vision_m0_anchor_replay.v1`，来源层级 `vision_pre_t0_closed_1m_reconstructed`，`exact_live_anchor=false`。M2/M3 概率来自冻结参数的因果重放，不是找回了原在线概率。

## 实际样本与时间切分

857个严格有效 RAW 窗口，去掉4个平价标签，剩853：

- 683个不晚于底座/Path选参截止，排除。
- 175个窗口能重建 M0，但其中只有120个晚于截止。
- 另50个截止之后的窗口缺少完整闭合历史，排除。
- 最终120个完整、非重叠十分钟窗口；非重叠不意味着统计独立。

按时间顺序切分，边界隔离各1个窗口，总3个。UTC如下；北京时间为 UTC+8：

| 分段 | 窗口数 | UP数 | 窗口起始范围 UTC |
|---|---:|---:|---|
| 初次训练 | 60 | 26 | 09-14 20:00 至 09-15 12:50 |
| 选参 | 17 | 8 | 09-15 13:10 至 15:50 |
| 独立校准 | 17 | 9 | 09-15 16:10 至 18:50 |
| 末段诊断 | 23 | 10 | 09-15 19:10 至 23:20 |

融合层最终在训练+选参77个窗口上重拟合；校准只见校准17个窗口。冻结模型均不重拟合。间断的缺失窗口不填造。

## 数学与实测指标

`q = sigmoid(b + γᵀr + (β2 + δ2ᵀr)logit(p2) + (β3 + δ3ᵀr)logit(p3))`。

r 包含最新 Path 的第3分钟上冲/下探 P50/P80/P95、P80不对称度以及相对第2分钟的变化，共9项；29个联合输入包含18个方向×路径交互。主项 λ=1、交互 λ=3，由选参段 Loss 选择，不用诊断段寻找最优设置。

以下所有数字来自相同23个末段窗口；Loss 指自然对数交叉熵，越低越好，AUC越高越好，Brier/ECE越低越好。AUC不是准确率，也不是上涨概率。

| 模型 | Log Loss | AUC | Brier | ECE（10等宽箱） |
|---|---:|---:|---:|---:|
| 固定 M2 | 0.547741 | 0.815385 | 0.181674 | 0.150525 |
| 固定 M3 | 0.591081 | 0.746154 | 0.205006 | 0.107322 |
| M2/M3无路径融合，原始 | 0.575775 | 0.776923 | 0.196311 | 0.097964 |
| 加性路径融合，原始 | 0.624111 | 0.823077 | 0.216279 | 0.134738 |
| 路径交互融合，原始 | 0.590318 | 0.823077 | 0.200618 | 0.230793 |
| 无路径融合，校准 | 0.631648 | 0.776923 | 0.220035 | 0.125121 |
| 加性路径融合，校准 | 0.638208 | 0.823077 | 0.222789 | 0.110764 |
| 路径交互融合，校准 | 0.619560 | 0.823077 | 0.213928 | 0.123691 |

交互版对比加性路径：Loss下降0.033793、Brier下降0.015661，AUC相同。对比无路径融合：AUC提高0.046154，但 Loss增加0.014543、Brier增加0.004307，概率质量未改善。单独固定M2的 Loss和Brier仍优于交互版。

交互版单调校准保留排序，所以AUC不变；虽然ECE下降，Loss和Brier都升高，状态为 `rejected_for_promotion`。不能只挑好看的ECE宣称校准成功，不能因为测试中M2较好就自动切换生产模型。

交互版原始概率范围24.37%至63.65%，校准范围33.26%至64.88%。实际23条中 M2 有效 logit权重范围0.166579至0.260923，M3为0.304126至0.354807：路径确实影响联合数学，但这是局部模型敏感度，不是市场因果效应或有用性的证明。

## 不确定性与发布状态

这是已被历史研究观察过的源数据，`future_oos=false`、`actionable=false`、`release_ready=false`。它是带严格底座截止的后置历史诊断，不是封存的新未来验证。

23个窗口只有10个UP/13个DOWN，AUC使用130个正负配对，不代表130个独立事件。10箱ECE在这样的样本量下不稳定。

额外探索性 circular moving-block bootstrap：块长3、10000次、种子20260917，固定已训练模型，对同一诊断窗口成对重采样。交互AUC的95%百分位区间约 `[0.659,0.969]`；交互减无路径Loss的区间约 `[-0.0204,0.0537]`，跨过0。该区间不含训练、选参和历史查看带来的不确定性，不是未来覆盖保证。不能证明交互版显著改进。

下一步应补齐与现有本地截止后窗口重叠的官方归档/真实锚点，再用新目录重复固定流程；冻结本次候选后积累未看过的新窗口作为未来OOS。不能为了改变这23条的结果反复调参。

## 可复查证据

所有运行目录均保持不可变：

- 锚点：`artifacts/research_runs/vision_m0_anchors_20260917_01/anchors.csv` 及 `manifest.json`。
- 训练：`artifacts/research_runs/fixed_direction_path_joint_vision_20260917_01/`。
- `model.json`：冻结模型、融合参数、校准器、来源哈希及截止时间。
- `report.json`：切分、拒绝原因、选参和诊断指标。
- `evidence.jsonl`：每窗口因果证据、标签和分段。
- `diagnostic_predictions.jsonl`：原始/校准预测及路径敏感度。
- `manifest.json`：11个来源/输出文件的SHA256；M0来源详情通过锚点哈希关联上游重建manifest。不要脱离上游manifest把该模型当成真实live锚点训练。

锚点SHA256：`de33a7e5e9c0d38cd3b3e28b846862ecc9865df830621b882ad90481f6cbab8a`。
本地数据集SHA256：`7e01e8ae14f6405dc720e4e58cba560aae84e424d9c4259e23e530a01cc7dafd`。

逐条独立复算三个融合模型及校准概率，最大绝对误差 `1.11e-16`；复算5个模型的Loss/AUC/Brier/ECE均与Rust报告一致。11个输出/来源哈希、2个归档官方校验以及上游锚点/本地数据集关联通过。

最新验证：核心数学3项、研究库97项、架构边界164项全部通过，workspace全目标检查及格式检查通过。未运行workspace全量长时归档测试；未提交、合并、推送、重启或部署。

复现训练（输出目录必须不存在）：

```bash
cargo run -p trading-research --bin train_fixed_joint_model -- \
  --input-dir artifacts/research_runs/raw_path_rust_v1_20260917_02 \
  --output-dir artifacts/research_runs/fixed_direction_path_joint_vision_NEW_RUN \
  --m2-model logs/ten_minute_m2_future_oos_v3/models/m2_z_only.v2.json \
  --m3-model logs/ten_minute_m2_future_oos_v3/models/m3_distance_shadow.v2.json \
  --m0-anchor-csv artifacts/research_runs/vision_m0_anchors_20260917_01/anchors.csv
```
