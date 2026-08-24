# Ten-Minute Path Risk V2 三头融合设计

## 目标

建立一个隔离、研究用途、不可执行的十分钟路径模型 V2。模型分别估计剩余路径的波动幅度、盘口驱动的先触方向和市场状态，再以状态条件化方式融合。V2 不替换 Path Risk V1，不读取 M2/M3 预测概率作为特征，也不改变 Crowd Entry、Alpha、Paper 或 Live 行为。

V2 首先要回答三个不同问题：

1. 从 M2/M3 观察点到固定结算边界，价格合理的上行和下行幅度是多少；
2. 在给定幅度门槛下，盘口与订单流更支持哪一侧先触达；
3. 当前处于低波动、连续扩张、跳跃冲击还是流动性真空状态，各子模型应获得多大权重。

## 方案比较

### 方案 A：单一树模型

把价格、成交、盘口和状态特征全部输入一个梯度提升模型，同时输出路径分位数与方向概率。实现最短，但会混合不同来源质量；历史样本没有盘口生命周期，容易让缺失模式代替真实结构，也很难解释哪个子问题失败。

### 方案 B：三头状态条件融合（采用）

独立训练波动分位数头、微观结构触达头和状态头。历史成交数据可预训练波动头，实时盘口 OOS 数据训练微观结构头；状态头只在两类信息同时可靠时学习融合权重。该方案允许每个头单独与其朴素基线比较，也能在盘口数据不可用时明确降级为“不输出联合结果”。

### 方案 C：神经序列或生成路径模型

使用 LSTM、Transformer、DeepLOB 或扩散模型从事件序列生成路径。它可能表达复杂非线性，但当前没有足够长、跨状态、可回放的完整逐笔盘口历史，容易过拟合且概率校准困难。本阶段不采用。

## 数据分层与身份

### 历史成交层

使用已经校验的 Binance Public Data `aggTrades` 与 Kline 重建数据。允许构建：

- 10/30/60/180 秒收益；
- 多尺度 realized variance；
- 上行与下行 realized semivariance；
- bipower variation、连续波动和 jump ratio；
- realized quarticity 与 volatility-of-volatility；
- 高低区间、成交到达强度、主动买卖不平衡；
- M2/M3 剩余时间、观察价格与固定结算线距离。

历史成交层不得生成 OBI、撤单、挂单寿命、refill、resiliency 或盘口真空。其输出固定为 `source_quality=reconstructed`、`actionable=false`。

### 实时盘口层

只使用本系统按事件时间采集并通过质量门禁的原始盘口和订单流：

- L1/L5/L10 加权 OBI 及其变化率与持续性；
- MLOFI/OFI；
- spread、microprice offset、book slope 与 convexity；
- add/cancel/execute imbalance；
- cancel-to-execute ratio；
- depth depletion、refill 速度与冲击后 resiliency；
- 盘口年龄、事件覆盖率、延迟和 feed health。

静态 OBI 不得被解释为真实买卖意图。盘口年龄超限、序列缺口、快照不连续或无法复原 add/cancel/execute 生命周期时，该阶段微观结构头不可评估。

### 切分与泄漏控制

M2/M3 同一十分钟窗口必须属于同一时间分区。所有 rolling、EWMA、状态和标准化参数只使用观察时间之前的数据。训练、选择、校准和最终留出之间设置事件 embargo。重复窗口、重叠标签区间和跨边界盘口事件必须拒绝。

## 子模型

### 1. 波动分位数头

目标不直接拟合绝对 bps，而是拟合剩余波动归一化后的上、下极值：

\[
Y^{up}=\frac{MFE_{bps}}{\hat\sigma_{remaining}+\epsilon},\qquad
Y^{down}=\frac{MAE_{bps}}{\hat\sigma_{remaining}+\epsilon}.
\]

`remaining volatility` 由仅含观察前数据的 HAR/SHAR 风格尺度模型估计。候选算法包括：

- 正则化 HAR/SHAR 基线；
- quantile gradient boosting；
- 带非交叉投影的现有线性 quantile 模型。

选择按事件块 walk-forward OOS 的联合 pinball loss、P50/P80/P95 coverage 和跨状态稳定性完成。树模型只有同时胜过 HAR/SHAR 和 V1 phase-only baseline 才能入选。

### 2. 微观结构触达头

在由训练分区冻结的波动门槛下，预测 `UP-first / DOWN-first / NEITHER`。首版比较：

- 正则化 multinomial logistic；
- 单调约束或平滑 GAM；
- 小深度 gradient boosting classifier。

OBI 只是输入之一。OFI、microprice、撤单/成交关系和韧性必须同时存在，使模型能够区分持续真实压力与瞬时假挂单。输出按 Brier、Log Loss、classwise calibration 和高置信错判率评估，不以 accuracy 单独选模。

### 3. 状态头

状态头使用只在观察时刻已知的波动和流动性事实，估计：

- `quiet`：低波动且盘口稳定；
- `continuous_expansion`：连续波动扩张；
- `jump_shock`：jump ratio/成交强度异常；
- `liquidity_vacuum`：深度下降、spread 扩张、恢复缓慢。

首版使用可审计的四状态 HMM 或 Markov-switching 模型，并与确定性分箱基线比较。状态标签和转移参数只能在训练分区拟合；若 HMM OOS 状态稳定性没有胜过分箱基线，则保留分箱，不为复杂而复杂。

## 融合

融合不是简单平均：

\[
P(S\mid X)=\sum_k P(R=k\mid X)P(S\mid X,R=k),
\]

其中 `S` 是先触方向，`R` 是市场状态。上、下路径分位数由波动头产生，并由状态条件缩放；微观结构头只修正触达顺序和触达概率，不直接任意放大路径 bps。

最终概率使用严格位于模型选择之后的独立校准段。候选校准器比较 identity、Platt 和 isotonic；只有 Brier 与 Log Loss 均不恶化且 ECE 有实质改善时才采用。路径分位数使用 split conformal 评估覆盖率，但不允许用校准掩盖基础模型劣于基线。

## 缺失、降级与错误处理

- 历史预训练只训练波动头，不训练或伪造微观结构头。
- 实时盘口不合格时，V2 报告 `microstructure_unavailable`，不得把缺失值当零。
- 状态头输入不完整时，报告明确 blocker，不回退到未标识的默认状态。
- 子头未通过门禁时，联合 artifact 为 `RESEARCH_REJECTED`。
- artifact 协议、数据哈希、特征顺序或 cutoff 不匹配时 fail closed。
- 所有产物新目录写入、原子持久化、不可覆盖，固定 `actionable=false`。

## 训练阶段

### 阶段一：历史波动头预训练

使用当前 12,727 个 Binance 重建窗口比较 HAR/SHAR、线性 quantile 与 quantile boosting。该阶段只决定波动尺度和 MFE/MAE 分位数，不产生完整 V2。

### 阶段二：实时盘口头 Future OOS 数据积累

在 M2/M3 固定观察点保存完整盘口特征与十分钟路径结算。冻结 schema 后只追加，不回填预测。至少覆盖三时段、多个波动状态，并报告有效窗口与缺失原因。

### 阶段三：状态条件融合

只有盘口头拥有足够的严格 Future OOS 样本后才训练状态头和融合器。融合训练使用事件块 nested walk-forward；最终留出段只评估一次。

## 发布硬门禁

V2 必须同时满足：

- 波动头在相同事件上胜过 HAR/SHAR、phase-only 和当前 V1；
- 触达头 Brier 与 Log Loss 胜过 class-frequency 和 OBI-only 基线；
- P50/P80/P95 覆盖率落入预先冻结的容差；
- 高置信错判率不高于冻结阈值；
- Asia、Europe、US 均有样本，且覆盖至少三种有效状态；
- 各状态与阶段不存在单一分层贡献全部优势；
- 校准不恶化 Brier 或 Log Loss；
- 全部数据、协议、因果性和 artifact 检查通过。

历史预训练通过不等于可发布。首次通过全部门禁也只进入 `COLLECTING_FUTURE_OOS`，不自动替换 V1 或启用交易。

## 产物与兼容性

新增独立协议和目录，不修改 V1 schema：

- `ten_minute_path_risk_v2_dataset.v1`；
- `ten_minute_path_risk_v2_volatility_head.v1`；
- `ten_minute_path_risk_v2_microstructure_head.v1`；
- `ten_minute_path_risk_v2_regime_head.v1`；
- `ten_minute_path_risk_v2_ensemble.v1`。

V2 读取共享的市场事实类型，但 V1 artifact、CSV、JSON 和启动脚本保持不变。研究 CLI 和输出目录单独命名，直到完成 Future OOS 审计才讨论兼容转发或替换。

## 测试与验收

测试先于实现，至少覆盖：

- realized variance、semivariance、bipower variation、jump ratio 和 quarticity 手算样例；
- OBI/OFI、microprice、撤单/成交和 resiliency 的事件序列样例；
- M2/M3 因果边界、同窗口分组、embargo 和无标签泄漏；
- 历史数据绝不生成盘口字段；
- 子模型确定性、分位数非交叉和概率归一化；
- 状态转移只依赖过去，重启后状态一致；
- 子头 blocker 阻止联合 artifact 升级；
- 原子写入、不可覆盖和 `actionable=false`；
- 与 V1 固定输入输出完全隔离；
- 完整 workspace 回归。

首个交付物是历史波动头算法对照报告，不宣称完整 V2 成功。只有真实盘口 Future OOS 数据达到门禁后，才交付三头联合报告。
