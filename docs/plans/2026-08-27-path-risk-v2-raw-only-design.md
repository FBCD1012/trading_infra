# Path Risk V2 Raw-only 输出设计

## 背景

Path Risk V2 当前同时保存原始与后置覆盖校准路径。首批 150 个完整 Future OOS
窗口显示，原始输出的加权 Pinball Loss 为 2.4641，平均绝对覆盖误差为 1.51%；
后置校准分别恶化到 2.4897 和 3.72%。校准器主要通过负修正缩窄路径区间，
没有在真实 OOS 中保护原始模型优势。

这些 150 个窗口已经参与本次输出协议选择，因此不得重新作为 raw-only 版本的
Future OOS 证据。

## 决策

- Path Risk V2 的当前预测链只输出模型原始 P50/P80/P95 上冲与下探路径。
- 后置覆盖校准不再参与实时推理、OOS 主指标、发布门禁或终端显示。
- HAR/Boosted 路径模型、特征契约、M2/M3 时钟、结算规则与浮点计算顺序不变。
- 旧 V1 artifact、状态、事件和报告保持只读兼容，不删除或改写。
- 新预测与 OOS 使用 V2 协议和独立输出目录，不回填旧窗口。
- 保持 `RESEARCH ONLY`、`NO TRADE`，不自动提升为可执行模型。

## 协议与数据流

新增 raw-only 预测协议，字段使用 `upper_bps` 与 `lower_bps`，各自严格包含
P50/P80/P95 三个非交叉分位数。新协议不包含 `calibrated_upper_bps` 或
`calibrated_lower_bps`。

当前冻结 V1 artifact 继续作为模型参数来源，但 raw-only 推理只读取 phase model 与
波动状态边界；校准修正数据仅由 V1 历史兼容读取器保留。新 OOS identity 显式绑定
raw-only 输出协议，避免同一 artifact SHA 在不同输出语义下混写。

新 OOS 状态、事件、报告与目录均使用 V2 identity。旧 V1 状态不得自动迁移到 V2；
V2 从切换后的下一个完整十分钟窗口开始积累。旧目录继续可审计。

## 指标与发布门禁

报告直接审计 raw-only 路径：

- Pinball Loss；
- P50/P80/P95 实际覆盖率与覆盖误差；
- M2/M3、上冲/下探及低/中/高波动分层；
- 相对冻结历史基线的 Pinball 改善。

发布门禁保持：

- 相对历史基线 Pinball 改善至少 10%；
- P80/P95 覆盖误差不超过正负 5%；
- 至少 1,000 个完整窗口；
- 低/中/高波动状态分别至少 100 个窗口；
- 所有输入保持因果、新鲜且质量合格。

## 显示

终端统一显示：

```text
[路径预测 M2] 波动=LOW | 尺度=...bps | 上冲P50/P80/P95=... | 下探=...
```

预测结算对比也只使用同一组 raw-only 数值，不出现“原始”“校准后”或影子校准文案。

## 兼容与回滚

- V1 JSON/CSV/artifact/state/report 读取能力保留在兼容路径。
- 新写入器只写 V2，不向旧目录双写。
- 回滚只需停止 V2 OOS 并恢复旧启动命令；旧账本和 artifact 未改变。
- 不删除任何模型、样本、pending settlement 或历史报告。

## 验收

- 固定输入下，V2 `upper_bps/lower_bps` 与 V1 `raw_upper_bps/raw_lower_bps`
  逐位一致。
- V2 序列化结果不存在任何 calibrated 字段。
- V2 报告的全部指标只使用 raw-only 路径。
- V1 历史 fixture 仍能加载和审计。
- 新 OOS identity 拒绝旧状态混入，新目录不回填历史预测。
- CLI、结算对比与启动脚本测试通过。

