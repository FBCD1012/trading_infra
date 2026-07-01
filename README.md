# BTC Event Contract Trading System

BTCUSDT 事件合约实时 Alpha 研究与纸面验证系统。

这个项目的目标不是直接自动开仓，而是把 **K 线结构、实时盘口、Alpha 规则、10 分钟事件结算** 串起来，持续记录策略在实盘行情里的纸面胜率，方便后续迭代和筛选真正有价值的交易规则。

## 当前状态

- 交易对：`BTCUSDT`
- 默认模式：`dry-run` / 观察模式
- 当前主线：实时 Alpha 策略 + 10m 纸面结算
- 盘口服务：本地 HTTP 服务，默认 `127.0.0.1:8787`
- 结算文件：`logs/alpha_paper_settlements.csv`
- 默认不写大体积实时 JSONL 日志，避免磁盘和内存压力

## 核心模块

```text
src/
  alpha.rs                 实时 Alpha 规则与候选选择
  app.rs                   策略主循环、纸面登记与 10m 结算
  features/engine.rs       K线结构、Supertrend、EMA、回踩、fakeout 等特征
  liquidity/               盘口工程：depth / aggTrade / bookTicker / 墙体质量
  trade_sim.rs             TP/SL 规则回测与网格搜索
  ruleset.rs               规则集验证
  backtest.rs              K线方向类回测
  optimization.rs          分层优化与候选挖掘
scripts/
  start_alpha_paper_fast.sh    网络探测 + 实时 Alpha 纸面测试
  start_alpha_paper_test.sh    低落盘纸面测试入口
  start_services.sh            同时启动盘口服务和策略服务
  tail_strategy_analysis.sh    监控历史 decisions.jsonl 的分析工具
docs/
  research/                    Alpha 研究记录
  plans/                       策略升级计划
```

## 快速启动

推荐使用网络探测版启动脚本：

```bash
cd /Users/dongqing/trading_system
./scripts/start_alpha_paper_fast.sh
```

它会先探测 Binance REST / WebSocket 端点，再启动：

1. 本地盘口服务：`127.0.0.1:8787`
2. 策略服务：实时 Alpha 分析
3. 10 分钟纸面结算记录

停止方式：

```text
Ctrl-C
```

## 纸面测试怎么结算

当实时 Alpha 命中并显示时，系统会登记一条纸面样本：

```text
[纸面登记] R2S-HQ 偏空 | 入场=xxxxx.xx | 结算=10分钟后
```

登记后等待 10 分钟，用当时最新价格做事件合约式结算：

- 多头：结算价 > 入场价，记为 `WIN`
- 空头：结算价 < 入场价，记为 `WIN`
- 相等：记为 `FLAT`

结果写入：

```text
logs/alpha_paper_settlements.csv
```

查看最近结算：

```bash
tail -n 20 logs/alpha_paper_settlements.csv
```

持续观察结算：

```bash
while true; do
  date '+%H:%M:%S'
  if [ -f logs/alpha_paper_settlements.csv ]; then
    tail -n 5 logs/alpha_paper_settlements.csv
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

- `logs/alpha_event_liquidity_tape.csv`：逐点记录 `T-5m ~ T+5m` 的盘口、CVD、深度压力、清算流、VP。
- `logs/alpha_event_liquidity_summary.csv`：每个 Alpha 事件的前后 5 分钟汇总。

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
不再作为新增 Alpha 的硬编码入口。

Alpha 命中时，独立的 `alpha_event_tape` 观察器会记录信号前后盘口路径；它只做研究落盘，
不参与策略评分、纸面登记或开仓判断。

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
