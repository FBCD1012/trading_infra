# Crowd Entry V6.3 Hybrid 与 Dual Shadow 退休设计

## 目标

退休已经完成历史比较责任的 V5/V6 Dual Shadow 运行链，保留 V5 基础蒙特卡洛数学和 V6 Joint Path 数学，将两者收敛为一个独立的 V6.3 Hybrid 研究预测头。V6.3 首期只运行 Shadow/OOS，不替换当前正式 Crowd Entry 输出，也不删除任何历史 CSV、JSON、SQLite、artifact 或日志。

本里程碑生产代码净减少不得低于 1,200 行，目标为 1,800 行。不得通过删除有效断言、压缩格式、宏展开或破坏历史协议兼容来达成减码。

## 当前问题

Dual Shadow 同时维护 V5、V6 的 opportunity、first-ready、comparison、settlement、恢复状态和多份持久化文件。这套基础设施用于验证 V6 是否胜过 V5，但不属于预测数学。它使同一市场事件经历多次冻结、恢复和结算，增加 Settlement Kernel 任务类型、运行时状态以及故障恢复复杂度。

当前 `joint_path_mode: shadow` 表明 V6 尚未正式接管输出。因此本批不能直接删除 V5 基础蒙特卡洛引擎，也不能未经 OOS 验证把 V6.3 切成 Formal。

## 方案选择

### 采用：单一 V6.3 Hybrid 生命周期

V5 只提供基础结算概率，V6 只提供路径结构和流动性状态，V6.3 负责唯一一次融合、冻结、持久化和十分钟结算。旧 Dual Shadow 的比较生命周期全部退休。

优点：删除冗余状态机和重复结算；保留两套已有数学信息；能够单独衡量融合是否真正改善概率质量。

### 不采用：立即删除全部 V5

这会同时改变运行结构和正式概率来源。当 V6 artifact 缺失、协议不匹配或校准未通过时没有兼容输出，风险过高。

### 不采用：只关闭 Dual Shadow 配置

这不会减少代码和维护面，失去本次重构价值。

## 模型边界

V6.3 的输入只包含已存在、可在同一决策时间获得的信息：

- V5 原始基础概率 `p_up_v5`；
- V6 路径得分或 Joint Path 原始概率；
- V6 数据质量、路径就绪状态和流动性质量；
- 必要的交互项。

首选融合形式为带正则化的逻辑融合头：

\[
\operatorname{logit}(P_{UP}^{V6.3}) =
\beta_0 +
\beta_1\operatorname{logit}(P_{UP}^{V5}) +
\beta_2 S_{path}^{V6} +
\beta_3 Q_{liquidity} +
\beta_4 S_{path}^{V6}Q_{liquidity}.
\]

系数只能从严格按事件时间切分的训练样本拟合，禁止人工指定“V5 占多少、V6 占多少”。训练 artifact 必须记录协议、特征顺序、系数、训练时间范围、样本数、OOS 指标和身份哈希。

V6.3 不复用 Dual Shadow 的 opportunity/first-ready/comparison 状态结构。它使用现有固定十分钟 OOS 共享生命周期，做到一个事件、一个预测记录、一个待结算记录、一个结算结果。

## 发布门禁

V6.3 首期状态固定为 `RESEARCH ONLY / SHADOW / NO TRADE`。必须在完全相同的 OOS 事件上同时对比：

- V5 单模型；
- V6 Joint Path 单模型；
- V6.3 Hybrid；
- 固定 0.5 基线。

V6.3 只有同时满足以下条件才有资格进入后续 Formal 设计：

- Brier 优于 V5、V6 中的最佳者，并优于 0.25；
- Log Loss 优于 V5、V6 中的最佳者；
- 高置信错判率不恶化；
- ECE 不出现实质恶化；
- 覆盖多个时段和波动状态；
- bootstrap 区间支持改善并非单纯小样本波动；
- artifact 缺失、陈旧或协议不匹配时明确不可评估，不允许静默回退成伪 V6.3。

## 删除边界

删除生产运行责任：

- `DualShadowEngine` 和 opportunity TTL；
- V5/V6 first-ready 双冻结；
- comparison 与 comparison settlement；
- Dual Shadow runtime JSON 状态和恢复；
- Dual Shadow 专属 recorder 路径；
- Settlement Kernel 中仅服务比较链的 payload、draft、resolution 和 adapter；
- snapshot processing 中只为 Dual Shadow 生成的 V5 reuse 分支；
- `dual_shadow_*` 运行配置、显示状态和专属测试胶水。

保留：

- V5 基础蒙特卡洛计算及固定 seed 回归；
- V6 Joint Path 输入、模拟、artifact、冻结与独立 OOS；
- 历史 Dual Shadow 文件原样留在磁盘；
- 历史 schema 的只读审计能力；
- Crowd Entry 现有正式十分钟结算行为。

旧 `dual_shadow_*` 配置字段在一个兼容周期内允许反序列化但不参与运行，并产生一次明确的弃用提示；示例配置移除这些字段。不得因为旧配置存在而启动旧比较链。

## 数据流

```text
实时联合市场帧
  ├─ V5 基础 Monte Carlo ─┐
  └─ V6 Joint Path ───────┼─ V6.3 Hybrid 推理
                          └─ 单次预测记录
                              └─ T0+600 秒单次结算
                                  └─ 统一 OOS 指标与报告
```

V5 或 V6 任一输入不可用时，V6.3 输出带原因的不可评估状态，不允许把单模型概率冒充融合概率。

## 减码预算

预计删除 1,800–3,000 行旧 Dual Shadow 生产与测试胶水；新增 750–1,300 行 V6.3 artifact、推理、OOS 和黄金测试。预计生产代码净减少 1,200–2,000 行，目标约 1,800 行。

减码统计必须分别报告生产 Rust、测试 Rust 和配置/脚本，不能用测试删除抵消生产增长。

## 验证与回滚

必须通过：

- V5 固定 seed 概率黄金回归；
- V6 固定 seed Joint Path 黄金回归；
- V6.3 artifact schema、身份哈希和推理黄金测试；
- V6.3 缺输入、陈旧输入和协议错配测试；
- 单次冻结、单次结算、重启恢复和幂等测试；
- 历史 Dual Shadow 文件不被移动、重写或删除的审计；
- Workspace 格式、检查、全量测试和架构边界测试；
- 生产代码净减码不少于 1,200 行。

每个阶段独立提交。失败时回退对应提交，不回滚或删除模型与研究数据。
