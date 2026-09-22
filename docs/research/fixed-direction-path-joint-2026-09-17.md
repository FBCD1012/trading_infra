# 固定旧 M2/M3 + 最新 Path：路径条件交互联合层

## 实现状态

用户批准的数学结构已接入新的 Rust 离线入口。首次使用原定输入在对齐门禁处 BLOCKED；随后使用官方 Vision 闭合1分钟数据重建缺失的 M0 输入，**已在新运行目录完成真实联合层训练和指标评估**。原失败运行保持不变。

最新结果见 [Vision + 本地 RAW 联合评估](fixed-direction-path-joint-vision-2026-09-17.md)。这是历史重建研究，不是实盘 OOS；校准不通过晋级门禁，没有上线。

之前 `raw_joint_interaction_rust_v1_20260917_01` 是重训 RAW 方向底座的实验，不属于这次固定旧方向模型的实现。旧实验和原模型均保留，不修改在线采集、不自动部署。

## 数学与训练

`q = sigmoid(b + γᵀr + (β2 + δ2ᵀr)logit(p2) + (β3 + δ3ᵀr)logit(p3))`。

M2/M3 原有参数冻结；最新 Path 文件也冻结。r 使用其第3分钟剩余上冲/下探 P50/P80/P95 对数、不对称度、相对第2分钟的不对称度和宽度变化，共9项。联合层有29个输入，包含18个方向×路径交互。详细未来路径标签不是预测输入。

主项和交互项单独正则化；主项 λ 取 0.01/0.1/1，交互 λ 为主项的1/3/10倍，按选择段 Log Loss 选择。标准化只见拟合输入。交互列通过尺度变换实现组别正则；加载保存的尺度和系数即可重现推断。

按完整窗口时间排序后，50%拟合、15%选择、15%校准、20%末段诊断，每个边界隔离一个窗口。融合最终在拟合+选择段重拟合；独立校准器为单调 ridge-Platt。校准劣化则标记 `rejected_for_promotion`，不重用诊断标签调校准器，不自动选用诊断中最好的模型。

对照：固定 M2、固定 M3、无路径方向融合、加性路径融合、路径交互融合。后3项分别保存原始/校准概率与指标。

可审计核心 `fusion_sensitivity` 返回当前路径下 M2/M3 的有效 logit 权重和各路径字段对原始概率的局部导数。它是模型敏感度，不是市场因果效应。末段预测文件会保存这些值，用于检查路径实际是否改变概率。

## 固定模型和输入约束

这次试跑显式使用当前旧实时入口所用文件：

- `logs/ten_minute_m2_future_oos_v3/models/m2_z_only.v2.json`，版本 `m2_z_only.v2-0afd268ceb6871dd5d5f7b12`。
- `logs/ten_minute_m2_future_oos_v3/models/m3_distance_shadow.v2.json`，版本 `m3_distance_shadow.v2-67fd2c69c008a98ee60a89d1`。
- 最新 Path：`artifacts/research_runs/raw_path_rust_v1_20260917_02/model.json`。

本入口支持该旧 v2 模型契约；不把另一份 probability-rebuild 模型默默转换为此版本。不同模型版本需要显式选择和对应适配。

M2 重放用原始 `z = distance_bps / (M0_volatility_bps * sqrt(remaining_seconds/600))`。M0 输入从原 `ten_minute_pricing_sample.v4` CSV 读取，沿用原 live loader 每窗口起始10秒内最早有效锚点；必须与 RAW 的 strike、窗口起止严格匹配。不能用 Path 的预测宽度、未来实现波动率或一个固定值代替。

Path 的训练和选参都见过数据，因此有效窗口必须严格晚于 `selected_through_ms`（本次 1789414800000），不只是晚于训练截止。这样才能直接使用最新冻结 Path，而不用改成另一套按折训练的 Path。

## 首次输入检查结果（保留失败记录）

试跑报告：`artifacts/research_runs/fixed_direction_path_joint_20260917_01/report.json`。

- 新冻结源857个严格有效窗口，其中4个平价无二元标签，剩853。
- 683个窗口未晚于冻结底座/Path选参截止，不能用于新联合层拟合。
- 剩170个窗口全部缺少原 M0 锚点，实际可对齐0个。
- 状态BLOCKED；没有联合训练完成、没有上线概率。门禁的120窗口是离线流程最低结构要求，不是质量/交易认可门槛。

输入副本和SHA256留在失败运行目录，供复盘；没有 COMPLETE manifest，不会被误认成可用候选。补齐对应时段的原锚点（或经验证的同协议重建）后，必须使用新输出目录重新运行。

```bash
cargo run -p trading-research --bin train_fixed_joint_model -- \
  --input-dir artifacts/research_runs/raw_path_rust_v1_20260917_02 \
  --output-dir artifacts/research_runs/fixed_direction_path_joint_NEW_RUN \
  --m2-model logs/ten_minute_m2_future_oos_v3/models/m2_z_only.v2.json \
  --m3-model logs/ten_minute_m2_future_oos_v3/models/m3_distance_shadow.v2.json \
  --m0-anchor-csv /absolute/path/to/verified_pricing_samples_v4.csv
```

验证包含：固定方向重放与参数不变、无效/未来输入拒绝、strike/clock一致、Path选参截止、畸形stump拒绝、合成条件交互学习及参数往返、数学局部导数有限差分。合成测试证明算法表达能力，不证明实际市场优势。

首次验证包含核心契约3项、研究库95项、架构门禁164项，workspace全目标检查和格式检查。后续 Vision 真实训练与最新验证结果见上述评估报告；历史 BLOCKED 不再代表最新状态。未提交、合并或推送。
