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
- 结算文件：`logs/alpha_paper_settlements_microstructure_v2.csv`
- 研究样本：`logs/microstructure_state_samples_v3.csv`
- markout 样本：`logs/microstructure_markouts_v3.csv`
- 默认不写大体积实时 JSONL 日志，避免磁盘和内存压力

数据版本约定：`v3` 是当前写入格式，带有 schema/feature 版本、运行批次、观测 ID、事件簇 ID、馈源时间和盘口更新序列；`v2` 只作为历史只读数据保留，不与当前运行混写。

研究分析产物也由 `config.yaml` 的 `research_outputs` 统一控制。文件名模板支持：

```yaml
research_outputs:
  artifacts_dir: artifacts/research_runs
  alpha_context_edge_report_template: artifacts/research_runs/alpha_strategy_test_{timestamp}.json
  microstructure_edge_report_template: artifacts/research_runs/microstructure_edge_{timestamp}.json
  three_state_backtest_report_template: artifacts/research_runs/three_state_backtest_{timestamp}.json.gz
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
  features/engine.rs       K线结构、Supertrend、EMA、回踩、fakeout 等特征
  liquidity/               盘口工程：depth / aggTrade / bookTicker / 墙体质量 / flow profile
  liquidity/microstructure.rs    多窗口 flow state、depth delta、shadow queue 研究逻辑
  trade_sim.rs             TP/SL 规则回测与网格搜索
  ruleset.rs               规则集验证
  backtest.rs              K线方向类回测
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

## 微观结构落盘

实时运行会采集两类盘口研究数据：

```text
logs/microstructure_state_samples_v3.csv
logs/microstructure_markouts_v3.csv
```

`microstructure_state_samples_v3.csv` 记录当下盘口状态：

- `flow_state`
- `flow_decay_score`
- `price_change_10s/30s/60s/180s/300s/600s`
- `cvd_trend`
- `depth_pressure`
- `vp_10m_position`
- `execution_grade`

`microstructure_markouts_v3.csv` 记录未来结算窗口：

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
`logs/alpha_context_markouts_v3.csv`。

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

## 纸面测试怎么结算

当实时 Alpha 命中并显示时，系统会登记一条纸面样本：

```text
[纸面登记] R2S-HQ 偏空 | 入场=xxxxx.xx | 结算=10分钟后
```

纸面结算 CSV 会记录入场后的路径质量：`mfe_bps/mfe_r` 表示最大有利波动，
`mae_bps/mae_r` 表示最大不利波动，`loss_category` 会给亏单贴上
`追尾 / 反抽 / 盘口背离 / VP空间不足 / 数据不健康 / 方向错误` 等标签。
风险报告会过滤极端异常收益样本，避免重启补结算或异常价格把 R2S-HQ 统计污染。

登记后等待 10 分钟，用当时最新价格做事件合约式结算：

- 多头：结算价 > 入场价，记为 `WIN`
- 空头：结算价 < 入场价，记为 `WIN`
- 相等：记为 `FLAT`

结果写入：

```text
logs/alpha_paper_settlements_microstructure_v2.csv
```

查看最近结算：

```bash
tail -n 20 logs/alpha_paper_settlements_microstructure_v2.csv
```

持续观察结算：

```bash
while true; do
  date '+%H:%M:%S'
  if [ -f logs/alpha_paper_settlements_microstructure_v2.csv ]; then
    tail -n 5 logs/alpha_paper_settlements_microstructure_v2.csv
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

## 回测与研究命令

方向类小回测：

```bash
cargo run --release -- backtest \
  --limit 10000 \
  --horizons 1,3,5,10 \
  --entry-mode structure-entry
```

赔率 `0.8R` 的 TP/SL 模拟：

```bash
cargo run --release -- trade-sim \
  --limit 200000 \
  --risk-bps 10 \
  --max-hold 10 \
  --payout-r 0.8 \
  --min-samples 100 \
  --min-win-rate 0.65
```

网格搜索：

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 7,8,10,12,13 \
  --max-hold 5,8,10,15,20,30 \
  --payout-r 0.8 \
  --min-samples 100 \
  --min-win-rate 0.65
```

规则集切分验证：

```bash
cargo run --release -- ruleset validate \
  --mode trade-sim-grid \
  --limit 500000 \
  --risk-bps 12,13 \
  --max-hold 20,30 \
  --payout-r 0.8 \
  --split-halves \
  --min-samples 100 \
  --min-win-rate 0.65
```

冻结三态研究策略的历史回放（600 秒结算、10 分钟事件簇、70/30 时间切分，使用 `+0.8R/-1R`）：

```bash
cargo run --release -- three-state-backtest \
  --include-legacy \
  --horizon-sec 600 \
  --payout-r 0.8 \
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

该报告默认读取干净运行文件 `logs/alpha_context_markouts_v3.csv`，按 Alpha 规则、方向、盘口先验状态、flow state、CVD、depth、VP
重新分组；它包含被盘口阻断的 shadow 样本，不等同于纸盘登记样本。实时扫描顺序是：盘口先验分类
（`Normal`、`Shock`、`Absorption`、`Vacuum`、`Exhausted`、`SpoofChurn`）→ 策略分析 → 10 分钟结算。
旧的 `v2` 文件保留为历史数据，不与新运行样本混合。

正式 Alpha 胜率和期望先按规则与方向生成 `600s` 事件簇，再按事件首次上下文分组，与 10 分钟结算周期保持一致；原始 CSV 行是审计观察，
不能直接当作独立交易次数。`MSR-REV-LONG` 在已有同方向样本等待结算期间不会重复登记。探索更短的
微观状态持续时间时仍可显式传入 `--cluster-gap-sec`，但该结果不得作为正式交易胜率。

盘口 Edge 报表不会把连续快照直接当成独立交易：原始 CSV 继续保留用于审计和回放，正式条件 EV、基准 EV、胜率使用事件簇代表行；默认连续事件簇间隔为 15 秒，可显式调整：

```bash
cargo run --release -- microstructure-edge \
  --path logs/microstructure_markouts_v3.csv \
  --horizon-sec 600 \
  --cluster-gap-sec 15 \
  --payout-r 0.8 \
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

当前实时参数统一按 10 分钟事件周期运行：`risk_bps=8`、`max_hold_minutes=10`、
`payout_r=0.8`。纸面 CSV 仍按事件合约 10 分钟结算记录胜负，用于观察实盘信号质量。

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
- 参数微调优先改 `alpha.rules.<RULE_ID>` 下的 `risk_bps`、`max_hold_minutes`、`min_liquidity_score`。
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

## Alpha 治理与复盘工具

新增策略不要只看几笔高光。先用纸面 CSV 做风险报告，再跑治理评估：

```bash
cargo run -- daily-report
cargo run -- ops-report
cargo run -- risk-report --source paper
cargo run -- governance evaluate
```

`daily-report` 是跑完一晚后的总入口：生成 `artifacts/daily_reports/YYYY-MM-DD.json`，
同时检查纸面结算 pending 队列是否有超过 `daily_report.pending_overdue_minutes`
仍未结算的样本。
`ops-report` 是日常首选入口：一次汇总纸面风险、Alpha 治理建议和各 feed 的 SLO。
`risk-report` 会按 Alpha 规则输出样本数、胜率、期望、最大连亏、回撤、Profit Factor。
`governance evaluate` 使用 `config.yaml` 的 `governance` 门槛评估当前 `live/paper/research`
配置，晋级仍需人工确认，连续不达标才建议降级。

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
4. 在 `config.yaml` 的 `alpha.live` / `alpha.paper` / `alpha.research` 中启用，并按需覆盖 `risk_bps`、
   `max_hold_minutes`、`min_liquidity_score`。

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
