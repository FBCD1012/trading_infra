# Path Risk V2 实时特征带与 Future OOS 设计

## 目标

为已经通过历史覆盖门禁的 Path Risk V2 候选提供与 Binance 历史重建同口径的实时输入和未来路径结算。实时特征必须在 M2/M3 观察时立即冻结，预测与结算物理分离，任何数据缺口都产生明确拒绝而不是默认值。

## 分层

- `trading-core`：模型中立的 aggregate-trade 路径特征数学、协议类型和质量检查；不依赖网络、存储或 research。
- `trading-runtime`：Liquidity 成交缓冲、M2/M3 调度、特征带与结算带写入。
- `trading-infra`：复用现有 append-only CSV、文件锁和原子状态能力。
- `trading-research`：加载冻结候选、消费特征带、写预测、关联结算并生成 Future OOS 报告。

Runtime 不依赖 research。现有交易策略、建议和执行路径不读取这些研究文件。

## 共享数学

输入为按 `(timestamp_ms, aggregate_trade_id)` 严格排序的 Binance aggregate trades。每条成交包含价格、数量和主动买方向。

在 M2=`T0+120s`、M3=`T0+180s`：

- observation 为 scheduled time 之前最后一笔成交，最大允许陈旧 2 秒。
- 10/30/60/180 秒价格变化使用各窗口内第一笔成交为基准。
- 每个窗口计算 RV、正负半方差、BPV、jump variation/ratio、realized quarticity、成交数、按 quote notional 加权的主动成交不平衡及 high-low range。
- volatility-of-volatility、180 秒成交到达强度及其余 V2 字段完全复用历史公式。
- M0 remaining volatility 继续来自冻结十分钟窗口的因果估计，不使用未来路径。

Rust 与 Python 使用固定成交序列黄金向量比较全部数值字段，容差 `1e-12`。不一致时禁止启动实时记录。

## 数据质量

20,000 条内存缓冲保持不变，但每帧必须证明最早成交覆盖到 `scheduled-180s`。缺失时记录 `insufficient_trade_coverage`，不生成预测。

其他阻断：

- duplicate_trade_id
- non_causal_trade_order
- stale_observation
- missing_horizon_base
- invalid_price_or_quantity
- missing_m0_remaining_volatility
- settlement_trade_gap

质量状态与 blocker 写入特征带；不可评估事件仍可审计，但不会进入模型。

## Runtime 状态引擎

Liquidity driver 持有独立的 research recorder：

1. 每个 UTC 十分钟窗口建立 M2/M3 pending 状态。
2. 到 scheduled time 后，从只包含历史成交的缓冲构建并立即追加 feature row。
3. 对可评估 row 保存 observation price 和后续 extrema accumulator。
4. 到 `T0+600s` 后使用第一笔及时结算成交封口，追加 settlement row。
5. 使用窗口、阶段和协议组成幂等键；重启从原子状态和 CSV ledger 恢复，不重复写入。

配置文件可调：启用开关、feature/settlement/state 路径、最大观察陈旧、结算宽限和最小历史覆盖。默认 research-only，不影响 Liquidity 健康状态。

## 文件协议

- `path_risk_v2_feature_tape_v1.csv`：身份、时间、观察价格、完整特征 JSON、source trade IDs、覆盖范围、质量状态、blockers、`actionable=false`。
- `path_risk_v2_settlement_tape_v1.csv`：同一幂等键、真实上下 excursion、发生时间、future variation、结算及时性、`actionable=false`。
- `path_risk_v2_feature_tape_state_v1.json`：pending 窗口、已写键和 artifact-independent recorder identity。

旧 CSV/JSON/SQLite schema 不变。

## Future OOS

Research OOS 初始化时冻结 volatility-head 与 coverage-calibration artifact 哈希。消费 feature row 后立即写 raw/calibrated 预测；settlement 到达后只补实际结果和指标，不重新拟合。

发布门禁保持：至少 1,000 个完整窗口、每种波动状态至少 100、P80/P95 覆盖误差 `±5%`、相对阶段常数基线 Pinball 改善至少 10%，且无身份错配、重复事件或恢复错误。

