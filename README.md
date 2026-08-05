# BTC Event Contract Microstructure Research System

BTCUSDT 事件合约实时 Alpha、盘口微观结构研究与纸面验证系统。

这个项目的目标不是直接自动开仓，而是把 **K 线结构、实时盘口、Alpha 规则、多时间窗口 markout、事件合约期望** 串起来，持续记录策略在实盘行情里的纸面表现，方便后续迭代和筛选真正有价值的交易规则。

当前项目判断：**系统方向是对的，但仍处于研究与 shadow 验证阶段**。系统已经能够持续采集主动成交、盘口补撤、深度压力、CVD、多窗口 flow state 与未来 markout；但 live 交易前仍需要用足够样本证明每个标签在指定结算周期上的正期望，而不是只看短期胜率。

事件合约研究默认按以下赔率口径评估：

```text
WIN  = +0.8R
LOSS = -1.0R
break-even win rate = 55.56%
```

因此系统更关注 `expectancy_r` / `EV`，而不是单纯概率。一个标签只有在指定 horizon、方向模型、样本数和近期稳定性同时通过时，才具备进入 shadow signal 或 paper 观察的资格。

## 当前状态

- 交易对：`BTCUSDT`
- 默认模式：`dry-run` / 观察模式
- 当前主线：实时 Alpha 策略 + 盘口微观结构样本采集 + 事件合约期望评估
- 盘口服务：本地 HTTP 服务，默认 `127.0.0.1:8787`
- 结算文件：`logs/alpha_paper_settlements_microstructure_v4.csv`
- 研究样本：`logs/microstructure_state_samples_v4.csv`
- markout 样本：`logs/microstructure_markouts_v4.csv`
- 默认不写大体积实时 JSONL 日志，避免磁盘和内存压力

数据版本约定：`v3` 是当前写入格式，带有 schema/feature 版本、运行批次、观测 ID、事件簇 ID、馈源时间和盘口更新序列；`v2` 只作为历史只读数据保留，不与当前运行混写。

研究分析产物也由 `config.yaml` 的 `research_outputs` 统一控制。文件名模板支持：

```yaml
research_outputs:
  artifacts_dir: artifacts/research_runs
  alpha_context_edge_report_template: artifacts/research_runs/alpha_strategy_test_{timestamp}.json
  microstructure_edge_report_template: artifacts/research_runs/microstructure_edge_{timestamp}.json
  three_state_backtest_report_template: artifacts/research_runs/three_state_backtest_{timestamp}.json.gz
  ten_minute_pricing_report_template: artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz
  forward_edge_report_template: artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json
  forward_edge_state_path: artifacts/research_runs/microstructure_edge_forward.state
```

`{timestamp}` 使用 UTC 时间戳，持续窗口报告使用 `{window_start}` / `{window_end}` Unix 秒。CLI 的 `--output-json`、脚本的 `REPORT_TEMPLATE` / `FORWARD_REPORT_TEMPLATE` 仍可覆盖配置。

## 核心模块

```text
src/
  alpha.rs                 实时 Alpha 规则与候选选择
  app.rs                   策略主循环、纸面登记与 10m 结算
  app/microstructure_samples.rs  实时盘口状态样本与未来 markout 收集器
  features/engine.rs       兼容旧 Alpha 特征，并行生成 10 分钟定价基础特征
  features/ten_minute_pricing.rs  合约几何、波动、路径、基差与 OI 定价特征
  alpha/ten_minute_pricing.rs     盘口投影、结构概率与固定赔率 EV
  app/ten_minute_pricing.rs       研究采样、pending 恢复与固定窗口结算
  settlement/                     SQLite 结算内核、适配器调度、trace、健康与安全归档
  liquidity/               盘口工程：depth / aggTrade / bookTicker / 墙体质量 / flow profile
  liquidity/microstructure.rs    多窗口 flow state、depth delta、shadow queue 研究逻辑
  ruleset.rs               规则集验证
  backtest.rs              固定周期 K线方向回测
  optimization.rs          分层优化与候选挖掘
scripts/
  start_alpha_paper_fast.sh    网络探测 + 实时 Alpha 纸面测试
  start_alpha_paper_test.sh    低落盘纸面测试入口
  start_services.sh            同时启动盘口服务和策略服务
  start_clean_research.sh      清理本项目旧进程后启动干净 v3 研究采集
  start_research_supervised.sh 监督研究进程、健康检查并自动重启
  tail_strategy_analysis.sh    监控历史 decisions.jsonl 的分析工具
docs/
  research/                    Alpha 研究记录
  plans/                       策略升级计划
```

## 当前研究重点

系统当前最重要的研究方向是：**用盘口微观结构解释短周期事件合约的延续、吸收、反抽和追尾风险**。

重点标签包括：

- `ValidContinuation`：严格多窗口延续。需要 60s/180s/300s/600s 价格与 CVD 同向扩展，且 impact efficiency 不能明显衰减。
- `ContinuationFlow`：方向一致但未达到严格延续确认，常用于识别假延续或尾段成交。
- `ExhaustedContinuation`：主动流还在，但价格扩展或 impact efficiency 衰减，重点观察 180s/300s 反抽。
- `AbsorptionConfirmed`：CVD 单边但价格不跟随，且后续出现 reclaim/反向确认。
- `MeanReversionRisk`：短窗口冲击与较长窗口上下文冲突，提示追单风险。

研究输出不是为了证明“某个方向一定涨跌”，而是回答：

```text
这个 flow_state 在 30s / 60s / 180s / 300s / 600s 后，
顺 CVD 下注还是反 CVD 下注更有事件合约正期望？
```

当前评价顺序：

1. `sample_count` 是否足够。
2. `expectancy_r` 是否为正，且高于随机波动。
3. 最近窗口是否没有明显衰减。
4. 方向模型是否稳定：`signed_cvd` 还是 `reversal`。
5. 是否与 depth pressure、VP 位置、盘口补撤行为冲突。

在样本不足时，即使短期胜率很高，也只能保留为 `research` 或 `shadow`，不能直接进入 live。

### 10 分钟定价平行迁移

新定价管道使用版本化的 `ten_minute_base.v1`、`ten_minute_orderbook.v1` 和
`ten_minute_pricing_context.v1`。它不读取 EMA、RSI、Williams R、Supertrend、35K、Wave、
Staircase、Pullback 等旧技术指标；这些字段暂时只为现有 Alpha 和历史 schema 保留。

新管道按 UTC 对齐的 10 分钟事件窗口运行：窗口开盘价是 strike，窗口末价以边界后的第一笔 Binance `aggTrade` 成交作为研究结算价；
第 0/3/5/8 分钟是同一事件的不同 as-of 观测，正式统计按 `event_cluster_id` 聚类，不能当成
四笔独立交易。每个节点只接受节点开始后 10 秒内且基础定价特征和 execution-grade 盘口均已就绪的第一帧；错过节点后
不会回填，未就绪首帧也不会提前占用采样槽。M0 只有在新窗口 1 分钟锚定 K 线已到达后才会落盘，
同一事件的 strike 和 target settlement 必须始终一致；任何冲突事件都会在采集端和研究加载端
同时被拒绝。当前结构概率只是未校准 benchmark，`allow_paper=false`、`allow_live=false`，
不会注册 Alpha 或改变现有纸盘。

```text
logs/ten_minute_pricing_samples_v4.csv
logs/ten_minute_pricing_markouts_v4.csv
logs/ten_minute_pricing_pending_v4.json
```

缺失值保持为空并写入 blockers；结算源、特征版本和统计协议哈希都会随 markout 落盘；候选更新只接受当前协议的 `AggTradeLast` 标签。迟于目标时刻 5 秒以上的结算写为 `INVALID_LATE`，不生成
虚假的 `0R`。GAM + Platt 首次训练要求 600 个独立事件、至少 120 小时跨度，并要求 Asia、Europe、US 三个 UTC 时段各覆盖至少 120 个独立事件；Platt 斜率必须为正，禁止校准层反转基础模型排序。训练完成后还需要至少 300 个严格未来独立事件。M0/M3/M5/M8 分别验证，只有某个节点自身累计至少 75 个可操作独立事件、固定 `+0.8/-1R` EV 为正且事件块 bootstrap 下界大于 0，该节点才会进入 `actionable_sample_minutes`。全局还必须满足 Brier 和 log loss 优于结构基准、ECE 不高于 0.04、无漂移；晋级仍必须人工批准。原始样本绑定数据协议哈希，训练门槛、ECE、漂移和候选审核门槛绑定独立治理策略哈希，因此调整治理政策不会废弃数据协议未变化的 v4 样本。

## 微观结构落盘

实时运行会采集两类盘口研究数据：

```text
logs/microstructure_state_samples_v4.csv
logs/microstructure_markouts_v4.csv
```

`microstructure_state_samples_v4.csv` 记录当下盘口状态：

- `flow_state`
- `flow_decay_score`
- `price_change_10s/30s/60s/180s/300s/600s`
- `cvd_trend`
- `depth_pressure`
- `vp_10m_position`
- `execution_grade`

`microstructure_markouts_v4.csv` 记录未来结算窗口：

每条当前样本还会绑定 `run_id`、`observation_id`、`event_cluster_id`、`depth_update_id`、交易所/本地时间、各馈源延迟和缺失原因。这样可以区分“同一事件的连续快照”和真正独立的盘口事件，也能把策略、盘口状态和 10 分钟结果精确关联。

其中 `research_action`、`research_direction`、`research_reason` 是独立的三态研究策略输出：

- `CONTINUATION`：多窗口价格与主动流方向一致，且 300s/600s 仍有确认；
- `ABSORPTION_REVERSAL`：主动流未推动价格，并有吸收或反向盘口确认；
- `NO_TRADE`：上下文缺失、追尾、衰竭或没有足够确认。

该三态策略只写入研究样本和 markout，不产生新的 Alpha 方向。

当前三态风险过滤只作为 Alpha 的 veto 层：盘口流明确处于追尾、衰竭，或吸收状态下 Alpha 仍顺着 CVD 追单时，会增加阻断原因；它不会替换现有 Alpha 规则。

- `horizon_sec`
- `raw_markout_bps`
- `signed_cvd_markout_bps`
- `reversal_markout_bps`
- `sample_type`
- `flow_state`
- `execution_grade`

事件合约研究时，`horizon_sec` 的含义如下：

```text
30   = 30 秒结算观察
60   = 1 分钟结算观察
180  = 3 分钟结算观察
300  = 5 分钟结算观察
600  = 10 分钟结算观察
```

如果对标短周期预测市场，重点看 `300s` 和 `600s`。如果只研究原始纸盘，则重点看 `600s`。

## 快速启动

推荐使用网络探测版启动脚本：

```bash
cd /Users/dongqing/trading_system
./scripts/start_alpha_paper_fast.sh
```

重新开始干净的 Alpha 盘口研究时，使用：

```bash
cd /Users/dongqing/trading_system
bash scripts/start_clean_research.sh
```

该入口只清理本项目的 `trading_system` 进程，不会删除旧的 `v2` 数据；新样本写入
`logs/alpha_context_markouts_v4.csv`。

需要连续运行并在进程异常退出后自动恢复时，使用监督入口：

```bash
cd /Users/dongqing/trading_system
bash scripts/start_research_supervised.sh
```

监督状态写入 `artifacts/research_runtime/supervisor_status.json`，包含健康检查、重启次数和各类数据文件最近更新时间。

它会先探测 Binance REST / WebSocket 端点，再启动：

1. 本地盘口服务：`127.0.0.1:8787`
2. 策略服务：实时 Alpha 分析
3. 10 分钟纸面结算记录

停止方式：

```text
Ctrl-C
```

## Polymarket 概率盘口

公开 Market Channel 可以独立采集每个合约 token 的完整概率盘口，不需要 API Key，也不会改变 Binance Alpha。默认配置通过公开 Gamma API 自动发现 BTC 5m/15m Up/Down 的当前和下一期 token：

```yaml
polymarket:
  assets: []
  auto_markets:
    - event_slug_prefix: btc-updown-5m
      contract_horizon_secs: 300
    - event_slug_prefix: btc-updown-15m
      contract_horizon_secs: 900
  gamma_api_url: https://gamma-api.polymarket.com
  resolved_assets_path: logs/polymarket_resolved_assets_v1.json
  discovery_refresh_secs: 60
  discovery_rollover_refresh_secs: 5
  discovery_rollover_lead_secs: 45
  discovery_rollover_grace_secs: 30
  latest_snapshot_interval_ms: 250
  max_event_lag_ms: 5000
  output_csv_path: logs/polymarket_probability_tape_v1.csv
  latest_quotes_path: logs/polymarket_latest_quotes_v2.json
  research_context_csv_path: logs/polymarket_research_context_v2.csv
  max_research_quote_age_ms: 2000
  high_probability_threshold: 0.65
  research_join_enabled: true
  record_depth_levels: false
```

然后启动：

```bash
cd /Users/dongqing/trading_system
bash scripts/start_polymarket_probability.sh
```

也可以临时传入固定 token；传入后本次进程不会启用自动发现：

```bash
POLYMARKET_ASSET_IDS="YES_TOKEN_ID,NO_TOKEN_ID" \
  bash scripts/start_polymarket_probability.sh
```

自动发现会同时订阅 Up/Down，并在窗口切换后刷新当前与下一期 token。解析结果原子写入 `logs/polymarket_resolved_assets_v1.json`。默认 `record_depth_levels: false`，只记录每个 outcome 的可成交 bid/ask、mid 和真实成交概率，避免深度档持续膨胀。需要研究 Polymarket 自身挂撤时才打开完整深度。

使用一键研究启动器时，配置了 `auto_markets` 或固定 `asset_id`，且 `research_join_enabled: true`，会自动启动 Polymarket sidecar：

```bash
cd /Users/dongqing/trading_system
bash scripts/start_clean_research.sh
```

每次成功登记的 Alpha 或成功写盘的盘口样本会按事件时间连接最近报价，并写入 `logs/polymarket_research_context_v2.csv`。连接严格要求报价不晚于样本且 `quote_age_ms <= 2000`；不满足时记录 `future_quote`、`stale_quote` 或 `no_quote`，概率字段留空。`quote_source` 会区分 `websocket` 与 `rest_midpoint`，该文件仅用于研究，不参与 live Alpha 决策。

### XPA-10M 跨市场概率研究

`XPA-10M` 按“Polymarket 共识 -> 内部公平概率偏差 -> 盘口持续确认 -> 研究指导”工作，只生成研究标签，不下单，也不修改现有 Live Alpha。5m/15m 方向合约会统一映射到 10 分钟；终值高于/低于目标价与期间触及目标价分开记录，目标价概率阶梯不单调时直接进入 `NoTrade`。

极端共识不会自动触发反向指导。只有 Poly 的 10s/30s 概率变化均开始反转，且盘口 CVD、depth、价格影响持续同向，同时不存在吸收或追尾风险时，状态才会从 `DivergenceWatch` 升级为 `ContrarianConfirmed`。

默认仅使用 XPA 自己已经结算的历史样本做校准，`seed_fair_from_alpha_history: false` 会阻止旧 Alpha CSV 参与冷启动。输出文件由 `cross_market_probability.signals_csv_path` 和 `pending_path` 配置。

```bash
bash scripts/start_clean_research.sh
bash scripts/analyze_cross_market_probability.sh
```

报告按 `Calibrating`、`ConsensusFollow`、`DivergenceWatch`、`ContrarianConfirmed` 和 `NoTrade` 分组。只有实际给出 Long/Short 指导的及时结算样本才计算胜率与固定 `+0.8/-1` EV。

研究表会区分 `Early5m/Partial5m/Late5m`、固定 10m token 的 `Direct10m/Partial10m/Late10m`，以及 `Early15m/Partial15m/TenMinuteOverlap15m/Late15m`。它同时记录合约剩余秒数、与 Alpha 600 秒结算的重合度、10s/30s 概率变化以及当时的 `flow_state/CVD/depth/VP/execution_grade`。只有高概率、方向一致、处于 `Early5m` 或固定 token 的 `Direct10m`，且盘口为严格延续确认时才标记 `PolyLiquidityConfirmed`；15m 自动合约只作为研究上下文，不会冒充 10m 确认。

截至当前官方 Gamma 系列可验证的是 BTC 5m 和 15m，10m slug 不存在，因此默认不会虚构 10m 市场。若以后官方上线 10m，可在确认 slug 与结算规则后再加入自动系列。

合约价格表示该 outcome 的市场隐含结算概率，不等同于 BTC 在周期内曾经触及某个价格的概率，除非合约本身就是按触达条件结算。

### Poly 双 5m 到 10m 的动态融合管道

新管道不把两个 5 分钟概率直接相乘，也不把 Poly 当成 Binance 的替代价格源。每个 10 分钟事件固定为 `C1=[T0,T0+5m)`、`C2=[T0+5m,T0+10m)`，在 `M0/M3/M5/M8` 四个时点做严格 as-of 采样；`M0/M3` 永远不能读取 C2 报价。

三条概率通道彼此独立：

- `Poly-only`：冻结 Markov 转移表把当前 5m 合约、距结算价标准化距离和所处阶段映射成 10m 路径概率。
- `Binance-only`：只使用 Binance 定价特征与冻结公平概率模型，不读取 Poly 概率。
- `Fused`：按阶段估计 `P(Poly | Binance状态, 最终方向)`，再做动态贝叶斯更新；模型缺失、版本漂移或任一输入不就绪时保持 `NoTrade`。

样本和结算分别写入 `logs/poly_two_leg_samples_v4.csv`、`logs/poly_two_leg_markouts_v4.csv`，pending 写入 `logs/poly_two_leg_pending_v3.json`。v4 数据只接受当前十分钟窗口已验证且全事件不可变的结算线，并继续保留 active-leg 概率、报价年龄、spread、剩余波动、10s/30s 概率变化、`z_to_strike` 和完整 `pricing_context_json`，因此可以在未来严格重放训练，而不依赖采样当时已经存在模型。

治理门槛为：至少 300 个校准事件、72 小时跨度、四个 UTC 六小时时段各 50 个事件；之后至少 500 个独立未来事件和 30 个完整两小时窗口。样本外 ECE 必须不高于 `0.04`，Fused Brier 必须同时优于 base-rate、Poly-only、Binance-only 和 Logistic 基准，固定 `+0.8/-1` 的 EV/Edge 置信区间下界必须大于 0，正 Edge 窗口占比必须至少 `75%`。

即使全部通过，状态也只会到 `QualifiedForReview`。配置强制 `allow_paper=false`、`allow_live=false`、`auto_register_paper=false`、`auto_register_live=false`，不会自动进入 Paper 或 Live。

```bash
cargo run --quiet -- poly-two-leg-report --config config.yaml
```

两小时 watcher 会在 600 秒结算延迟之后生成压缩报告并更新融合治理；任一报告或治理失败只记录告警，不会停止盘口 Discovery。

## 纸面测试怎么结算

当实时 Alpha 命中并显示时，系统会登记一条纸面样本：

```text
[纸面登记] R2S-HQ 偏空 | 入场=xxxxx.xx | 结算=10分钟后
```

纸面结算 CSV 会记录入场后的路径质量：`mfe_bps` 表示最大有利波动，
`mae_bps` 表示最大不利波动，`loss_category` 会给亏单贴上
`追尾 / 反抽 / 盘口背离 / VP空间不足 / 数据不健康 / 方向错误` 等标签。
风险报告会过滤极端异常收益样本，避免重启补结算或异常价格把 R2S-HQ 统计污染。

登记后等待 10 分钟，用当时最新价格做事件合约式结算：

- 多头：结算价 > 入场价，记为 `WIN`
- 空头：结算价 < 入场价，记为 `WIN`
- 相等：记为 `FLAT`

结果写入：

```text
logs/alpha_paper_settlements_microstructure_v4.csv
```

查看最近结算：

```bash
tail -n 20 logs/alpha_paper_settlements_microstructure_v4.csv
```

持续观察结算：

```bash
while true; do
  date '+%H:%M:%S'
  if [ -f logs/alpha_paper_settlements_microstructure_v4.csv ]; then
    tail -n 5 logs/alpha_paper_settlements_microstructure_v4.csv
  else
    echo "暂无结算CSV"
  fi
  sleep 60
done
```

## 低落盘模式

`start_alpha_paper_test.sh` 和 `start_alpha_paper_fast.sh` 默认启用低落盘：

```text
NO_DISPLAY_LOG=1
DISABLE_DECISION_LOG=1
DISABLE_LIQUIDITY_READINESS_LOG=1
DISABLE_ALPHA_SHADOW_LOG=1
ALPHA_PAPER_COMPACT_CSV=1
```

默认只保留核心结算 CSV，不写：

- `logs/strategy_display_*.log`
- `logs/decisions.jsonl`
- `logs/liquidity_readiness.jsonl`
- `logs/alpha_shadow.jsonl`

另外会保留 Alpha 事件盘口路径，用于研究信号前后 5 分钟的盘口变化：

- `logs/alpha_event_liquidity_tape_microstructure_v2.csv`：逐点记录 `T-5m ~ T+5m` 的盘口、CVD、深度压力、清算流、VP。
- `logs/alpha_event_liquidity_summary_microstructure_v2.csv`：每个 Alpha 事件的前后 5 分钟汇总。
- `logs/microstructure_time_windows_v2.csv`：升级后 Alpha 触发点的 10s/30s/60s/180s/300s/600s flow profile。
- `logs/depth_delta_tape_v3.csv`：升级后逐档盘口 add/cancel/execute 估算，并保留 exchange update id 链。
- `logs/shadow_queue_orders_v3.csv`：按真实 aggTrade 消耗队列前方量的 shadow queue fill/markout/toxic 记录；旧 v2 触价模型不与新数据混用。

如果只想极低落盘，可以加：

```bash
DISABLE_ALPHA_EVENT_TAPE=1 ./scripts/start_alpha_paper_fast.sh
```

如果需要详细审计，可以临时打开：

```bash
cd /Users/dongqing/trading_system
NO_DISPLAY_LOG=0 \
DISABLE_DECISION_LOG=0 \
DISABLE_LIQUIDITY_READINESS_LOG=0 \
DISABLE_ALPHA_SHADOW_LOG=0 \
ALPHA_PAPER_COMPACT_CSV=0 \
./scripts/start_alpha_paper_fast.sh
```

## 盘口健康检查

策略依赖三路实时盘口：

- `depth`
- `aggTrade`
- `bookTicker`

查看盘口健康：

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/health
```

关键字段：

```text
high_confidence_ready      是否高可信盘口就绪
feeds_connected           已连接数据流
latest_data_confidence    High / Medium / Low
latest_execution_grade    是否达到执行级延迟
max_total_latency_ms      三路 feed 最大延迟
missing_feeds             缺失的数据流
```

查看盘口快照：

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/snapshot
```

运行服务时，以下两个缓存会每 30 秒原子刷新一次，文件修改时间可用来判断缓存是否新鲜：

```text
logs/current_liquidity_health.json
logs/current_liquidity_snapshot.json
artifacts/research_runtime/supervisor_status.json
```

缓存中的 `missing_feeds` 和 `latest_execution_grade=false` 不会被启动脚本修饰或隐藏；如果它们持续出现，说明当前盘口源确实缺失或延迟不满足执行级标准。

## Crowd Entry 十分钟蒙特卡洛研究

Crowd Entry 是隔离的 Research-only 命令。它只读取已有盘口服务，不读取 Polymarket，
不注册 Alpha、Paper 或 Live 策略，也没有下单路径。它与正在运行的其他策略进程共享只读行情，
但使用独立状态库和独立输出文件。

首次或代码更新后编译一次：

```bash
cargo build --release
```

之后直接启动编译好的程序，不需要每次通过 `cargo run` 检查和编译依赖：

```bash
./target/release/trading_system crowd-entry-forecast \
  --config config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir logs/crowd_entry_forecast
```

每个固定十分钟窗口只在第一帧合格快照上运行一次订单流 Monte Carlo。模拟概率、随机种子、
输入参数、结算基准和建议随合约冻结；后续同向共振或反向证据只记录路径，不重新计算本轮概率。
`simulation_probability` 是未校准的模拟概率，不是历史胜率或已校准概率。输入不足时显示具体
`NOT_READY` 原因，不生成 50/50 占位值。

事件结果严格按本轮窗口开盘价结算：目标时刻价格高于开盘为 `UP`，低于开盘为 `DOWN`，
相等为 `FLAT`。信号出现时的价格只用于记录人工观察路径，不作为事件合约 strike。

独立输出文件：

```text
logs/crowd_entry_forecast/forecasts_v3.csv
logs/crowd_entry_forecast/paths_v2.csv
logs/crowd_entry_forecast/monte_carlo_probabilities_v1.csv
logs/crowd_entry_forecast/monte_carlo_settlements_v1.csv
logs/crowd_entry_forecast/settlement_control_v3.sqlite3
```

其中概率文件每个十分钟合约最多一行；结算文件记录实际 UP/DOWN/FLAT、及时性和 Brier 概率误差。
这些 v3/Monte Carlo 文件不会与旧的 Crowd Entry v2 数据或系统共享结算数据库混写。

## 回测与研究命令

方向类小回测：

```bash
cargo run --release -- backtest \
  --limit 10000 \
  --horizons 1,3,5,10 \
  --entry-mode scan-close
```

这里的多周期输出仅用于观察价格路径，不参与正式策略 EV。`structure-entry` 仅用于研究价格触碰后的路径，不能作为事件合约收益。规则验证、策略优化、盘口 Edge、三态回放和 XPA-10M 仍从信号时点起固定结算 10 分钟；新版 10 分钟定价研究单独使用对齐事件窗口，不混用两种样本。

固定周期规则集验证：

```bash
cargo run --release -- ruleset validate \
  --limit 500000 \
  --min-samples 100 \
  --min-win-rate 0.65
```

项目不再提供 TP/SL 首触模拟。正式研究口径为固定 600 秒结算、`WIN=+0.8R`、
`LOSS=-1R`；MFE/MAE 仅用于观察信号后的价格路径，不改变胜负。

新版 10 分钟定价报告（正式候选只读取当前 v4 协议 markout；通用报告兼容旧 schema 仅用于审计，按事件做 70/30 时间切分并输出压缩 JSON）：

```bash
cargo run --release -- ten-minute-pricing-report \
  --train-fraction 0.7 \
  --bootstrap-iterations 2000
```

报告同时给出 Brier、无条件基准 Brier、log loss、ECE、固定 `+0.8/-1R` 方向 EV、
两小时正 EV 窗口占比和独立事件 block-bootstrap 区间。字段缺失、旧 schema、迟到结算不会
进入正式结论。

十分钟候选挖掘使用独立的三阶段时间管道：

```text
CalibratingBins -> Discovering -> FrozenValidating
```

前 600 个满足 120 小时与三时段覆盖要求的独立事件用于冻结连续特征分桶并训练首版 GAM + Platt，不计入未来验证。分桶冻结后，每个完成的两小时
窗口会生成最多二阶条件组合，分别评估 Up/Down 的 `+0.8/-1R` EV、同采样阶段且特征可用的
同触发分钟的独立对照、Edge、Fisher 精确检验和 Benjamini-Yekutieli FDR。候选容量是生成期
整窗硬门槛，不会按当窗表现截断；任一配置采样点缺失、窗口重叠、倒序、重复使用历史事件簇
或未完成结算的窗口不会写入状态。加载器会按当前 `max_markout_lag_ms` 重新检查每行
`lag_ms`，不会直接信任旧文件中的 `timely` 标记。达到发现门槛的候选从下一窗口
开始只使用新样本验证，最终状态只能是
`FrozenValidating`、`QualifiedForReview` 或 `RejectedByEvidence`。

单窗口手动更新命令：

```bash
cargo run --release -- ten-minute-candidate-update \
  --window-id 1783643820_1783651020 \
  --window-start-ms 1783643820000 \
  --window-end-ms 1783651020000 \
  --finalized-at-ms 1783651620000
```

持续研究时，`scripts/watch_microstructure_edge.sh` 会在同一个已结算两小时窗口后调用该命令。
状态写入 `logs/ten_minute_candidate_validation_v6.json`，报告压缩归档在
`artifacts/research_runs/ten_minute_candidates/`。配置硬性禁止自动注册 Paper 或 Live；
`QualifiedForReview` 仍需人工批准，后续证据恶化时会自动降回 `FrozenValidating`。

冻结三态研究策略的历史回放（600 秒结算、10 分钟事件簇、70/30 时间切分，使用 `+0.8R/-1R`）：

```bash
cargo run --release -- three-state-backtest \
  --include-legacy \
  --train-fraction 0.7
```

该命令会重新从状态 CSV 计算 `CONTINUATION`、`ABSORPTION_REVERSAL`、`NO_TRADE`，不复用旧标签，
并将结果压缩写入 `artifacts/research_runs/three_state_backtest_*.json.gz`。

实时 Alpha 与盘口上下文的 10 分钟条件 Edge：

```bash
cargo run --release -- alpha-context-edge \
  --recent-hours 6 \
  --min-samples 10 \
  --top 30
```

该报告默认读取干净运行文件 `logs/alpha_context_markouts_v4.csv`，按 Alpha 规则、方向、盘口先验状态、flow state、CVD、depth、VP
重新分组；它包含被盘口阻断的 shadow 样本，不等同于纸盘登记样本。实时扫描顺序是：盘口先验分类
（`Normal`、`Shock`、`Absorption`、`Vacuum`、`Exhausted`、`SpoofChurn`）→ 策略分析 → 10 分钟结算。
旧的 `v2` 文件保留为历史数据，不与新运行样本混合。

正式 Alpha 胜率和期望先按规则与方向生成 `600s` 事件簇，再按事件首次上下文分组，与 10 分钟结算周期保持一致；原始 CSV 行是审计观察，
不能直接当作独立交易次数。`MSR-REV-LONG` 在已有同方向样本等待结算期间不会重复登记。探索更短的
微观状态持续时间时仍可显式传入 `--cluster-gap-sec`，但该结果不得作为正式交易胜率。

盘口 Edge 报表不会把连续快照直接当成独立交易：原始 CSV 继续保留用于审计和回放，正式条件 EV、基准 EV、胜率使用事件簇代表行；默认连续事件簇间隔为 15 秒，可显式调整：

```bash
cargo run --release -- microstructure-edge \
  --path logs/microstructure_markouts_v4.csv \
  --cluster-gap-sec 15 \
  --min-samples 20
```

报告中的 `raw` 是原始行数，`事件簇` 才是正式统计使用的数量；95% CI 继续按 10 分钟 block bootstrap 计算，因此不会把连续快照的数量误当成同等数量的独立证据。

一键测试当前已选 Alpha 策略（默认最近 6 小时、600 秒结算、5 秒事件簇、最少 10 个独立事件，并自动压缩报告）：

```bash
./scripts/test_alpha_strategies.sh
```

研究全部匹配候选或只看允许执行的样本：

```bash
SELECTED_ONLY=0 ./scripts/test_alpha_strategies.sh
EXECUTION_ALLOWED_ONLY=1 ./scripts/test_alpha_strategies.sh
```

90 天历史微观结构回填（真实分钟 CVD、5m OI、`±0.20%` 近端盘口量能；清算流仅使用本地 Tape 实际覆盖）：

```bash
./scripts/backfill_microstructure_90d.sh
```

阶梯策略微观结构消融：

```bash
cargo test --test staircase_research staircase_microstructure_90d_research -- --ignored --nocapture
```

缓存写入 `.cache/research/microstructure_BTCUSDT_1m_90d.jsonl`，报告写入
`artifacts/research_runs/2026-06-29-staircase-microstructure-90d.json`。缺失的 OI、清算流或盘口分钟保持
`null`，不会按零值参与过滤。该管道只服务 `research`，不会自动改变 `alpha.live` 或 `alpha.paper`。

阶梯生命周期状态转移研究：

```bash
cargo test --test staircase_transition_research -- --ignored --nocapture
```

状态机按 `形成 -> 加速 -> 衰竭 -> 首次破位 -> 回抽 -> 二次确认` 记录状态进入事件，前 60 天拟合
微观因子分位，后 29 天保持边界不变做验证。结果写入
`artifacts/research_runs/2026-06-30-staircase-state-transition-90d.json`，仍然只属于 `research`。

两个空头候选的月度与锚定前推验证：

```bash
cargo test --test staircase_transition_research -- --ignored --nocapture
```

同一次回放还会写入 `artifacts/research_runs/2026-06-30-staircase-short-walk-forward-90d.json`。
报告分别标记单个前推窗口是否通过、三个时间段是否一致，以及是否具备进入 `paper` 的资格。

扩展到 180 天时，先回填独立缓存，再用同一个测试入口回放：

```bash
python3 scripts/backfill_microstructure_90d.py \
  --days 180 \
  --end 2026-06-28 \
  --output .cache/research/microstructure_BTCUSDT_1m_180d.jsonl \
  --jobs 6

STAIRCASE_MICROSTRUCTURE_CACHE=.cache/research/microstructure_BTCUSDT_1m_180d.jsonl \
  cargo test --test staircase_transition_research -- --ignored --nocapture
```

180 天报告使用六个独立 30 天段，以及四个锚定前推窗口（训练 60/90/120/150 天，验证后续
30 天）。结果写入 `artifacts/research_runs/2026-06-30-staircase-short-walk-forward-180d.json`。
当前 `FirstBreak-Short-DepthAbsorption`、`SecondConfirmation-Short` 和
`Acceleration-Short-BuyAbsorption` 均未通过全部样本外窗口与月份一致性要求，因此保持 `research`，
不会进入 `paper` 或 `live`。

同一状态转移报告的 `factor_trajectories_5m` 会把状态进入前五分钟的方向化 CVD、OI 与深度斜率，
按固定 10 分钟赢家/输家分别统计均值和中位数。斜率只使用事件发生时及更早的数据；缺失源保持
缺失，不补零。该字段用于研究“持续吸收/去杠杆/深度失效”，不直接构成实时开仓条件。

360 天制度稳定性复核：

```bash
python3 scripts/backfill_microstructure_90d.py \
  --days 360 --end 2026-06-28 \
  --output .cache/research/microstructure_BTCUSDT_1m_360d.jsonl --jobs 6

STAIRCASE_MICROSTRUCTURE_CACHE=.cache/research/microstructure_BTCUSDT_1m_360d.jsonl \
  cargo test --test staircase_transition_research -- --ignored --nocapture
```

`SecondConfirmation-Short-OiPositive` 在10个连续样本外月窗合计 `89/150`（59.3%），但较老
180天仅 `45/86`（52.3%），最近120天为 `44/64`（68.75%）。因此它属于制度相关研究候选，
不是全周期 Alpha，当前仍不进入 `paper/live`。报告写入
`artifacts/research_runs/2026-06-30-staircase-short-walk-forward-360d.json`。

同一 360 天报告还会写入 `regime_buckets`，专门解释该候选为什么近期变强。当前最值得继续
验证的门控不是单独 `OI正斜率`，而是：

- `SecondConfirmation-Short + OI正斜率 + depth_support_slope < 0`
- 360天：`22/31`，固定10分钟胜率 `70.97%`，touch期望 `+0.117R`
- 最近120天：`15/20`，固定10分钟胜率 `75.0%`，touch期望 `+0.200R`
- 更老样本：`7/11`，固定10分钟胜率 `63.64%`，touch期望 `-0.018R`

解释：二次确认短空出现时，OI继续增加，且盘口深度支持方向恶化，像是空头延续里对手盘承接
失败。样本仍偏小，所以只作为下一轮研究门控，不直接进入实时执行。

报告里的正式候选名为 `SecondConfirmation-Short-OiPositive-DepthWorsening`，会出现在
`formal_research_candidates`。当前晋级结果：

- `status=research_only`
- `eligible_for_paper=false`
- 原因：全周期样本只有 `31` 笔，最近120天只有 `20` 笔，未达到 `min_all_samples=100`
  和 `min_recent_samples=30`

后续如果继续推进，优先扩大样本或做更稳的制度门控；不要只因为最近胜率高就接入实时。

## 当前实时 Alpha

当前实时策略只做空，启用：

- `R2S-HQ`：偏空高质量 Alpha

当前实时策略统一按固定 10 分钟事件周期运行：`WIN=+0.8R`、`LOSS/FLAT=-1R`。
纸面 CSV 按同一口径记录胜负；MFE/MAE 只保留 bps 路径诊断，不参与结算。

`R2S-ST-FAR` 当前放在 `alpha.paper`，用于隔夜纸面观察，不作为主实时策略。
多头 Alpha 和 E3R 波段规则保留在 `alpha.research`，用于后续回测/挖掘，不参与实时结论和纸面结算。

`config.yaml` 里按三层管理 Alpha：

```yaml
alpha:
  live:      # 主实时策略；允许进入实时首页和纸面登记
  paper:     # 旁路纸面观察；用于隔夜验证，不当成主策略结论
  research:  # 只做回测/挖掘；不参与实时结论和纸面结算
```

旧的 `alpha.enabled` 只做老配置兼容：只要 `live` / `paper` / `research` 任意一层存在，
系统就以三层配置为准，忽略 `enabled`。新调整策略不要再改 `enabled`。

策略升降级原则：

- 只想今晚观察某个策略：只改 `config.yaml` 的 `alpha.paper`。
- 想让策略成为主实时策略：只改 `config.yaml` 的 `alpha.live`，前提是已经有纸面记录和回测证据。
- 只做回测挖掘：放在 `alpha.research`。
- 已存在的策略不要为了升降级改 Rust 代码；Rust 代码只在新增 Alpha、修改公式、修 bug 时改。
- 盘口确认门槛微调只改 `alpha.rules.<RULE_ID>.min_liquidity_score`；结算周期和赔率不是规则参数。
- 策略状态只看 `alpha.live` / `alpha.paper` / `alpha.research`：
  - `live`：进入主实时结论和纸面登记。
  - `paper`：旁路观察和纸面验证，不作为主实时策略。
  - `research`：只保留给回测和挖掘，不参与实时结论。

实时策略通过 `src/alpha/registry.rs` 的 `AlphaRegistry` 统一注册。老的
10m 窗口评分、35K 结构、fakeout、trend alignment 继续作为特征工程和解释层，
不再作为新增 Alpha 的硬编码入口，也不再作为纸面登记的一票否决门槛；追尾、
反抽、结构冲突等问题应进入时机评分、风险报告和亏单分类。

Alpha 命中时，独立的 `alpha_event_tape` 观察器会记录信号前后盘口路径；它只做研究落盘，
不参与策略评分、纸面登记或开仓判断。

## 一键启动全部研究管道

统一使用一个公共入口：

```bash
bash scripts/start_all_research.sh
```

它会启动十分钟定价、Poly 两腿、跨市场概率、Alpha context、Alpha paper、
microstructure、discovery 和 frozen validation，并持续监督全部子进程。按 `Ctrl-C`
停止整场会话。

这个启动入口不会归档、移动、删除、截断或重置任何已有数据。旧数据归档属于独立维护操作，
不会被启动脚本隐式执行。

第一次 `Ctrl-C` 就是完整退出命令，不存在第二次确认。最外层 owner 会立即停止监督器和
watcher，服务层同时请求策略、盘口和 Poly 数据服务完成最小刷盘；所有层只回收自己启动的
直属进程。服务层默认给 Rust 35 秒完成 drain，外层 owner 的等待期限依次为 40、45、50 秒，
因此子层可以先完整落盘；期限内未退出的具名进程会被自动强制回收，不需要再次按键。正常退出
不会出现匿名的 `Terminated: 15`。

底层引擎或数据协议换代时，先预览完整活动代：

```bash
cargo run --release -- archive-generation plan --run-id <generation>
```

确认后执行：

```bash
cargo run --release -- archive-generation run --run-id <generation>
```

如果需要在验证成功后直接开始新一轮：

```bash
cargo run --release -- archive-generation run \
  --run-id <generation> \
  --start-after
```

`--start-after` 只存在于 `run`；归档或完整性校验失败时不会启动研究服务。已有归档可以独立复验：

```bash
cargo run --release -- archive-generation verify \
  --archive artifacts/runtime_resets/fresh_research/<generation>
```

归档范围包括结算数据库、正式样本/markout/
pending/状态/报告，以及当前决策日志、Alpha shadow、盘口深度带、Poly 概率带、流动性
墙和运行快照；不会移动 `.legacy`、离线回填源、replay 输入和未被当前配置引用的历史
候选输入。归档保存在
`artifacts/runtime_resets/fresh_research/<generation>/`，同时保留逐文件 SHA-256
清单、未压缩原件和重新读取校验后的 `research-generation.tar.gz`。该归档链路已由
Rust 强类型配置和模块化事务实现，不再依赖 Python。

## Alpha 治理与复盘工具

新增策略不要只看几笔高光。先用纸面 CSV 做风险报告，再跑治理评估：

```bash
cargo run -- daily-report
cargo run -- ops-report
cargo run -- risk-report --source paper
cargo run -- governance evaluate
```

`daily-report` 是跑完一晚后的总入口：生成 `artifacts/daily_reports/YYYY-MM-DD.json`，
并从统一结算数据库读取 `pending / overdue / retry / quarantined / unacked / degraded`。
仍处于 `legacy` 或 `shadow` 的通道会另外显示 `legacy_pending`，避免把旧队列和内核任务混为一谈。
显式 `--pending-json` 只用于检查单个旧队列。
`ops-report` 是日常首选入口：一次汇总纸面风险、Alpha 治理建议和各 feed 的 SLO。
`risk-report` 会按 Alpha 规则输出样本数、胜率、期望、最大连亏、回撤、Profit Factor。
`governance evaluate` 使用 `config.yaml` 的 `governance` 门槛评估当前 `live/paper/research`
配置，晋级仍需人工确认，连续不达标才建议降级。

### 统一结算运维

统一结算控制面默认使用：

```text
logs/settlement_control_v1.sqlite3
logs/settlement_control_v1.sqlite3-wal
logs/settlement_control_v1.sqlite3-shm
```

`config.yaml` 的 `settlement.lanes` 为六条通道分别选择 `legacy`、`shadow` 或 `kernel`。
默认仍是 `legacy`；每次只切一条通道，重启服务后先观察日报与 shadow comparison，再继续切换。

按 settlement ID 或 trace ID 查询完整生命周期：

```bash
cargo run -- settlement-trace --id alpha_paper:<signal_id>
cargo run -- settlement-trace --id microstructure:<observation_id>:600
cargo run -- settlement-trace --id <trace_id> --json
```

Shadow 不一致记录保存在同一 SQLite 数据库：

```bash
sqlite3 logs/settlement_control_v1.sqlite3 \
  "select lane, settlement_id, matched, diff_json, compared_at_ms
   from settlement_shadow_comparisons
   where matched = 0
   order by compared_at_ms desc limit 50;"
```

备份运行中的数据库时应使用 SQLite 在线备份，不能只复制主文件而遗漏 WAL：

```bash
sqlite3 logs/settlement_control_v1.sqlite3 \
  ".backup 'artifacts/settlement-control-backup.sqlite3'"
```

回滚时先把对应 lane 从 `kernel` 改回 `shadow` 或 `legacy` 并停止写入，再从最近的
`artifacts/runtime_resets/<run_id>/archive-event.json` 查到原路径。只有确认数据库、
业务 CSV 和 trace 都已经备份后，才恢复旧 pending 文件并重启。

`daily-report` 只会归档配置中已知、且已经切到 `kernel` 的旧 pending 文件。文件先复制到
`artifacts/runtime_resets/<run_id>/`，生成并读取验证 `legacy-pending.tar.gz`，成功后才移除
原文件；目录、glob、未知文件和仍为 `legacy/shadow` 的通道不会被归档。

回放与数据 SLO 使用 JSONL 作为第一版稳定接口：

```bash
cargo run -- replay verify --input logs/replay/strategy/events.jsonl --decision-receive-time-ms 1234567890
cargo run -- slo report --input artifacts/slo/price.jsonl --feed price
```

实时运行会旁路追加 compact 策略事件和 Feed SLO：

- `logs/replay/strategy/runtime_events.jsonl`：K线、盘口快照、OI 刷新的统一时间戳事件。
- `artifacts/slo/price.jsonl`：策略价格源延迟。
- `artifacts/slo/kline.jsonl` / `artifacts/slo/spot_kline.jsonl`：合约和现货 K 线延迟。
- `artifacts/slo/liquidity.jsonl` / `artifacts/slo/liquidity_execution.jsonl`：盘口快照和执行级延迟。
- `artifacts/slo/open_interest.jsonl`：OI 刷新成功/失败和延迟。

后续实时落盘只要写入同样 envelope，就能离线复放同一段行情，检查信号有没有使用未来数据，
以及价格、K线、盘口、OI、清算流各自的可用率和尾部延迟。

新增 Alpha 策略的步骤：

1. 在 `src/alpha/rules/` 新增一个规则文件，实现 `AlphaRule`。
2. 在 `src/alpha/rules/mod.rs` 导出规则类型。
3. 在 `src/alpha/registry.rs` 的 `build_rule` 和默认配置里注册规则。
4. 在 `config.yaml` 的 `alpha.live` / `alpha.paper` / `alpha.research` 中启用，并按需覆盖
   `min_liquidity_score`。

详细研究记录见：

- `docs/research/r2s-hq-short-alpha.md`
- `docs/research/long-alpha-exploration.md`
- `docs/research/alpha-ruleset-implementation-plan.md`

## 配置

主配置文件：

```text
config.yaml
```

常用配置区域：

```text
lookback            REST 启动种子长度
kline_structure    35K 结构参数
alpha              实时 Alpha 启用列表和规则参数
liquidity           盘口延迟、feed、墙体质量参数
event_window        10m 事件窗口参数
alert               CSV / JSONL 输出路径
```

默认策略不会真实下单。`dry_run: true` 是当前推荐状态。

## 测试

运行全部测试：

```bash
cargo test
```

格式化：

```bash
cargo fmt
```

## 注意事项

- 这是研究和纸面验证系统，不是生产自动交易机器人。
- 当前不包含手续费、滑点或真实撮合；历史盘口研究仅使用 Binance `bookDepth` 的 `±0.20%` 聚合档，
  不等同于逐笔 L2 订单簿回放。
- 实时盘口高可信不等于一定可开仓，还需要 Alpha、方向、盘口确认、阻力/支撑墙质量共同通过。
- `logs/`、`.cache/`、`target/` 默认不上传 GitHub。
- 如果 Binance 连接抖动，可以优先使用 `start_alpha_paper_fast.sh`，必要时再配置本地代理。
