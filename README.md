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

## 当前实时 Alpha

当前实时策略只做空，启用：

- `R2S-HQ`：偏空高质量 Alpha

当前实时参数按 500k K线 TP/SL 网格回测收缩为：`risk_bps=8`、`max_hold_minutes=5`、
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
- 当前不包含手续费、滑点、真实撮合、历史盘口回放。
- 实时盘口高可信不等于一定可开仓，还需要 Alpha、方向、盘口确认、阻力/支撑墙质量共同通过。
- `logs/`、`.cache/`、`target/` 默认不上传 GitHub。
- 如果 Binance 连接抖动，可以优先使用 `start_alpha_paper_fast.sh`，必要时再配置本地代理。
