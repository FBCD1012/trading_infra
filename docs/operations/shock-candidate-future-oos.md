# 反扫候选 Future OOS

该程序前瞻验证冻结的`EXHAUSTION_ABSORPTION`状态，不交易、不调参、不回填。

先构建三个专用二进制：

```bash
cd /Users/dongqing/trading_system
cargo build --release -p trading-infra --bin binance_rest_gateway
cargo build --release -p trading_system --bin trading_system
cargo build --release -p trading-research --bin shock_candidate_oos --bin freeze_failed_retest_thresholds
```

然后一键启动：

```bash
TRADING_RUNTIME_ROOT=/Users/dongqing/trading_system bash scripts/start_shock_candidate_oos_live.sh
```

主判定始终使用冻结的5/15/30秒特征；3/5/8/13/21/30/45/60秒只写入旁路研究字段。V3使用观察截止前60秒的因果Wall V2历史，生成紧凑动态墙特征，包括接近撤退弹性、墙迁移、成交兑现、撤单、补单韧性和正则化冲击响应。动态墙字段只作为联合研究证据，不改变冻结候选判定。

启动器同时启用事件驱动的FailedRetest V5状态采集。V5在每个新的aggTrade前沿检查最近5秒的因果成交：根据价格位移方向选择主动进攻侧，只要求该侧主动成交额、成交笔数达到冻结强度门槛且价格同向推进。它不再要求V3的pressure、pressure acceleration和aligned response change三个条件同时满足，也不再只在第120/180秒建链。

V6同一时间只跟踪一条活动事件链，并在建链后保留5秒冷却，避免滚动窗口重复记录同一次冲击。冻结阈值位于`artifacts/research_runs/failed_retest_thresholds_v1_20260921_01/thresholds.json`，实时账本位于`logs/shock_candidate_future_oos_v6/`。原V5/V4账本保持不变；V3基线账本仍位于`logs/shock_candidate_future_oos_v3/`。

启动器在首次进入V6前，会使用`logs/agg_trade_evidence_v1.csv`的固定长度快照重放V6状态机，并把历史结果写入独立的`logs/shock_candidate_future_oos_v6_history/`。该目录的`historical_replay_manifest.json`固定声明`future_oos: false`；历史重算可以作为训练/研究输入，但不能进入正式Future OOS评分。

CLI分别显示`V6历史重算`和`V6实时OOS`两个进度条。进度条计数口径是“至少完成一个十分钟checkpoint结算的不同episode”；`独立10m`另行展示严格不重叠数量，因此不能把事件数解释成独立十分钟样本数。

当前首次V6历史快照结果为：696个重算事件、653个已完整结算事件、53个严格不重叠十分钟已结算事件、48个不可用结算。未通过V6因果边界和完整结算要求的V5记录没有被迁移。

V5阈值仅用于冻结状态协议，来自启动前的exact-local数据且不读取十分钟结算标签。它不是概率模型，不提供AUC、Log Loss、Brier或ECE，所有输出继续保持`RESEARCH ONLY · NO TRADE`。

## V6 状态边界修复

V6保留V5的五秒事件冲击入口，但修正了状态证据复用：第二波攻击在首次进入`RETESTING`的成交前沿冻结，`FAILED_RETEST`与`BREAKTHROUGH`只允许读取该前沿之后的新成交。同一交易所毫秒内的多笔aggTrade使用`(event_time, aggregate_id)`共同排序，不会因为时间戳相同而跨越因果边界。

吸收候选还要求后续成交冲击的价格响应效率不高于首波攻击；即使旧冻结阈值高于1，也不能把响应增强的行情解释成吸收。该约束是状态定义而非根据V5结算结果拟合的新阈值。

V6账本位于`logs/shock_candidate_future_oos_v6/`。报告将事件行数与严格不重叠的十分钟episode数分开，并把结算拆成`settled`、`pending`和`unavailable`；状态结果按恢复方向分别报告。V5账本保持不变，不能与V6合并评估。

CLI中的`待结算`只统计仍可能正常完成的观察；已经错过结算期限的观察单独显示为`不可用结算`。V3报告同时提供`session_rejections`、按`event_id + reason`去重的`cumulative_rejections`以及保留历史重复审计行的`cumulative_rejection_rows`。进程重启会从拒绝账本恢复已尝试身份，禁止重复追加同一个拒绝事件。
