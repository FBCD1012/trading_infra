# BTC Event Contract Research System

面向 BTCUSDT 永续合约与公开事件合约的实时盘口、Alpha、概率研究和统一结算系统。

系统把 Binance 盘口、逐笔成交、K 线、持仓量、清算流和 Polymarket 公开报价组织成可审计的研究样本，并以固定十分钟事件合约进行结算、报告和治理。默认配置是 `dry_run: true`；模型研究管道不会自动晋升到 Paper 或 Live。

> 这里的 `+0.8R / -1R` 是项目统一使用的研究收益口径，不代表交易所保证的真实成交收益。任何 Live 阶段名称都只是 Alpha 注册层级；是否允许真实执行仍受 `dry_run`、策略权限和人工批准共同约束。

## 当前运行边界

| 层级 | 含义 | 默认行为 |
| --- | --- | --- |
| Research | 采样、概率、路径、候选发现和样本外验证 | 只落研究数据，不改变实盘决策 |
| Paper | 使用固定事件合约口径登记与结算 | 不发送真实订单 |
| Live | Alpha Registry 中允许进入实时决策评估的策略层级 | 默认仍由 `dry_run: true` 阻止真实执行 |

以下管道明确保持 Research-only：Crowd Entry、十分钟定价、XPA-10M、Poly 2×5m、Binance Fair、Bayesian Fusion 和 Frozen Validation。对应配置中的 `allow_paper`、`allow_live`、`auto_register_paper`、`auto_register_live` 默认均为 `false`。

## 系统总览

```text
Binance Futures / Spot             Polymarket Gamma / CLOB
          │                                  │
          ├── depth / aggTrade / bookTicker  ├── 市场发现 / WS / REST 回退
          ├── K线 / OI / liquidation         │
          ▼                                  ▼
                Liquidity Service :8787
                  │ snapshot / health
                  ▼
        特征工程与独立研究上下文
          │ order book / flow / VP
          │ Alpha / 10m / Crowd / Poly
          ▼
        策略与概率研究管道
                  │
                  ▼
        Settlement Kernel / Crowd DB
                  │
                  ▼
          CSV / JSONL / 报告 / Trace
```

完整架构图见 [docs/trading-system-architecture.mmd](docs/trading-system-architecture.mmd)。

## 快速启动

### 1. 主研究会话

在项目根目录运行：

```bash
bash scripts/start_all_research.sh --config config.yaml
```

这个入口会统一构建 release 二进制，然后启动：

- 受监督的 Liquidity Service 与 Alpha 主运行时；
- 配置启用时的 Polymarket 公开概率采集器；
- 微观结构、Alpha、十分钟候选和 Poly 两腿研究窗口；
- Frozen Validation、Fusion 治理报告、daily/risk 报告；
- 健康检查、异常重启和单实例保护。

`start_all_research.sh` 不启动隔离的 Crowd Entry 研究进程。Crowd Entry 有自己的状态、CSV、JSONL 和 SQLite，需按下一节另开终端启动。

首次启动需要编译 Rust release，耗时取决于本机缓存；编译完成后，Liquidity 健康检查默认最多等待 90 秒。之后的盘口就绪取决于实时 feed，而不是 Settlement 数据库全表扫描。

### 2. Crowd Entry 十分钟概率管道

先保持主研究会话或 Liquidity Service 正在运行，再在第二个终端执行：

```bash
cargo build --release

./target/release/trading_system crowd-entry-forecast \
  --config config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir logs/crowd_entry_probability_v1
```

必须在当前 checkout 中先完成 `cargo build --release`。如果切换到另一个 worktree，该 worktree 有独立的 `target` 路径，不能假设主目录中的二进制自动存在。

Crowd Entry 的正式结论是终端中的 `★ 蒙特卡洛结算概率`：

```text
主方向           UP（看涨）57.6%
对手方向         DOWN（看跌）42.4%
主方向置信区间   UP 55.3%–59.7%
概率状态         研究概率 · 未校准 · 非实盘指令
```

`散户激活分布` 表示模拟路径中 LONG/SHORT/未激活的分布，不是最终 UP/DOWN 结算概率。

### 3. 仅启动盘口与 Alpha 核心服务

```bash
bash scripts/start_services.sh --config config.yaml --release
```

该命令默认以 dry-run 启动 Liquidity Service、Alpha runtime，并在配置允许时启动 Polymarket sidecar。不要为了“看见数据”使用 `--live`；盘口、研究和结算在 dry-run 下都会正常运行。

### 4. 仅启动 Polymarket 公开概率采集器

```bash
bash scripts/start_polymarket_probability.sh --config config.yaml --release
```

采集器使用公开 Market Channel，不需要 API key。未传 `--asset-id` 时，使用 `config.yaml` 中的静态资产或自动市场发现配置。

### 5. 查看盘口健康与快照

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/health | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v1/liquidity/snapshot | python3 -m json.tool
```

停止前台会话时按一次 `Ctrl-C`。启动脚本会同时向盘口、策略、Poly 和报告 watcher 发出停止请求，再并行等待它们排空；第二次 `Ctrl-C` 只用于进程未能在宽限时间内退出的情况。

## 当前管道目录

| 管道 | 主要输入 | 主要输出 | Readiness / 治理 | 是否影响真实交易 |
| --- | --- | --- | --- | --- |
| Liquidity / Order Book | Binance depth、aggTrade、bookTicker | `:8787` snapshot/health、盘口与流特征 | 盘口状态、置信度、execution grade、延迟和 age 同时通过 | 为 Alpha 提供基础门控；自身不下单 |
| Open Interest | Liquidity Service 独占轮询 Binance OI | snapshot 中 value/time/age/fresh/error | 保留最后成功点；真正缺失或过期才降级 | 可作为研究特征，不阻塞基础盘口 |
| Liquidation | Binance forceOrder stream | 清算流与 observed/fresh/age/reason | 未观察或超过 idle timeout 仅降级清算组件 | 不阻塞基础盘口 readiness |
| Alpha Registry | K线结构、盘口、流、VP、OI | decisions、Alpha markouts、Paper settlement | Live/Paper/Research 分层，规则和状态机隔离 | 仅在多重执行许可下可能影响决策；默认 dry-run |
| 10m Pricing | Binance 基础特征、盘口、跨市场上下文 | samples、markouts、pending、压缩报告 | 独立协议 hash、校准与未来样本验证 | Research-only |
| Crowd Entry | Liquidity snapshot、逐笔流、共享 OI | 独立 CSV/JSONL/SQLite、Monte Carlo 概率 | 成交样本、完整盘口、固定 T0+600s、未校准标识 | Research-only |
| Polymarket Collector | Gamma 自动发现、CLOB WS、REST fallback | probability tape、latest quotes、research context | quote age、spread、严格 as-of | 只提供公开概率研究上下文 |
| XPA-10M | Poly 概率与独立 Binance fair | signals、pending | `live_enabled: false`，独立样本阈值和 edge/EV 门槛 | Research-only |
| Poly 2×5m | 连续 C1/C2、M0/M3/M5/M8 as-of | samples、markouts、Markov model | 精确合约时钟、quote age、spread | Research-only |
| Binance Fair / Fusion | Binance-only fair、Poly Markov、阶段证据 | fair/fusion model、governance state、压缩报告 | 校准事件、未来窗口、ECE、CI、正 edge 窗口比例 | 禁止自动注册 Paper/Live |
| Microstructure | depth delta、aggTrade、queue、CVD、VP | state samples、markouts、time windows、forward reports | 独立事件聚类、2h 窗口、冻结后样本隔离 | Research/Paper 上下文；不自动晋升 |
| Settlement | 各管道登记的固定边界任务 | SQLite WAL、official CSV、trace/health | 首个边界后 aggTrade、timely/late、幂等 ACK | 负责记录结算，不负责发送订单 |
| Daily / Risk | Paper outcomes、SLO、pending 与 Settlement health | dated JSON/TXT；失败 `.error` | 报告失败与实时采集隔离，可下轮重试 | 不影响核心采集和决策 |

## 盘口 readiness 与数据健康

### 基础盘口何时算完整

`high_confidence_ready=true` 需要同时满足：

- order book 为 `Ready`；
- data confidence 为 `High`；
- snapshot 和 latency 都是 execution grade；
- depth、aggTrade、bookTicker 没有必需 feed 缺失；
- 总延迟不超过 `liquidity.max_signal_latency_ms`；
- 盘口 age 不超过 `liquidity.max_orderbook_age_ms`。

OI 和 liquidation 不参与这个基础门槛。因此 OI 暂时 stale 或清算流尚未出现，不应让真实 depth/aggTrade/bookTicker 盘口被误判为不完整。

健康接口重点字段：

| 字段 | 含义 |
| --- | --- |
| `high_confidence_ready` | 基础盘口是否满足高置信执行级要求 |
| `missing_feeds` | 缺失的必要 feed |
| `latest_execution_grade` | 最新快照是否可用于执行级判断 |
| `max_total_latency_ms` / `max_orderbook_age_ms` | 当前最大链路延迟和盘口年龄 |
| `trade_flow_ready` / `depth_pressure_ready` | 成交流和深度压力特征是否可用 |
| `open_interest_observed/fresh/age_ms/last_error` | 共享 OI 的观测、时效与最近错误 |
| `liquidation_feed_observed/fresh/age_ms/status_reason` | 清算 feed 的观测和时效状态 |

### Volume Profile 独立窗口

aggTrade 先进入当前分钟聚合桶，内存最多保留约 24 小时分钟桶，然后分别计算：

| Profile | 自身覆盖要求 | 预热期间显示 |
| --- | --- | --- |
| VP 10m | 约 10 分钟成交覆盖 | `10m/覆盖Xm`，未满前不 ready |
| VP 1h | 约 1 小时成交覆盖 | 不再借用 10 分钟数据冒充 ready |
| VP 4h | 约 4 小时成交覆盖 | 独立等待 4 小时覆盖 |
| VP 24h | 约 24 小时成交覆盖 | 独立等待 24 小时覆盖 |

实现允许一个分钟桶的边界容差，但每个窗口必须覆盖自己的时间跨度。长窗口未 ready 不会阻止基础盘口显示，只会阻止依赖该独立确认的策略条件。

### Binance seed、OI 与 liquidation 恢复

- Binance seed 失败后按 1、5、15、30、60 秒退避，之后持续每 60 秒重试；成功后自动合并，不要求重启。
- Liquidity Service 是实时 OI 的唯一拥有者。单次刷新失败不会清空最后成功点，也不会造成每轮“降级/恢复”抖动。
- liquidation 健康使用配置的 idle timeout；状态是 `never_observed`、`fresh` 或 `idle_timeout_elapsed`。
- 任一可选 feed 的错误都记录在其所属组件，不应阻塞 Binance 盘口、Poly 或 Settlement 主循环。

## 输出文件

所有相对路径都以项目根目录为基准，实际值以 `config.yaml` 为准。

### 实时盘口与 Alpha

| 路径 | 内容 |
| --- | --- |
| `logs/current_liquidity_health.json` | 监督器缓存的最新健康状态 |
| `logs/current_liquidity_snapshot.json` | 监督器缓存的最新盘口快照 |
| `logs/decisions.jsonl` | Alpha 决策日志 |
| `logs/liquidity_readiness.jsonl` | 盘口门控变化 |
| `logs/alpha_context_markouts_v4.csv` | Alpha 上下文 markout |
| `logs/alpha_paper_settlements_microstructure_v4.csv` | Paper 固定合约结算 |
| `logs/alpha_event_liquidity_tape_microstructure_v2.csv` | Alpha 事件盘口 tape |

### 微观结构与十分钟研究

| 路径 | 内容 |
| --- | --- |
| `logs/microstructure_state_samples_v4.csv` | 微观结构状态样本 |
| `logs/microstructure_markouts_v4.csv` | 多 horizon markout |
| `logs/depth_delta_tape_v3.csv` | 深度 add/cancel/execute tape |
| `logs/shadow_queue_orders_v3.csv` | Shadow queue 模拟成交 |
| `logs/ten_minute_pricing_samples_v4.csv` | 十分钟定价采样 |
| `logs/ten_minute_pricing_markouts_v4.csv` | 十分钟固定边界结果 |
| `logs/ten_minute_candidate_validation_v6.json` | 候选治理状态 |

### Polymarket 与跨市场融合

| 路径 | 内容 |
| --- | --- |
| `logs/polymarket_probability_tape_v1.csv` | 原始公开概率 tape |
| `logs/polymarket_latest_quotes_v2.json` | 最新 Poly 报价 |
| `logs/polymarket_research_context_v2.csv` | 严格 as-of 研究上下文 |
| `logs/cross_market_probability_signals_v4.csv` | XPA-10M 信号 |
| `logs/poly_two_leg_samples_v4.csv` | C1/C2 两腿阶段样本 |
| `logs/poly_two_leg_markouts_v4.csv` | 两腿结算样本 |
| `logs/ten_minute_fair_model_v3.json` | Binance-only fair 模型 |
| `logs/cross_market_fusion_model_v3.json` | 跨市场融合模型 |
| `logs/cross_market_fusion_state_v3.json` | Fusion 治理状态和失败原因 |

### Crowd Entry 独立目录

使用 `--output-dir logs/crowd_entry_probability_v1` 时，主要文件包括：

| 路径 | 内容 |
| --- | --- |
| `signal_forecasts_v1.csv` | 冻结信号与主区/不利区 |
| `signal_monte_carlo_input_snapshots_v1.csv` | Monte Carlo 输入快照 |
| `signal_monte_carlo_probabilities_v1.csv` | UP/DOWN 概率和置信区间 |
| `signal_monte_carlo_settlements_v1.csv` | Monte Carlo 固定十分钟结算 |
| `signal_crowd_path_probabilities_v1.csv` | 条件路径概率 |
| `signal_crowd_path_settlements_v1.csv` | 路径分类结算 |
| `formal_signals.jsonl` / `path_events.jsonl` / `settlements.jsonl` | 可追溯生命周期事件 |
| `runtime_state.json` | 重启恢复状态 |
| `signal_settlement_control_v1.sqlite3` | Crowd Entry 隔离结算数据库 |

### 报告与控制面

| 路径 | 内容 |
| --- | --- |
| `logs/settlement_control_v1.sqlite3` | 主运行时统一 Settlement 控制面 |
| `artifacts/research_runs/` | 微观结构、Alpha、10m、Poly/Fusion 压缩报告 |
| `artifacts/daily_reports/` | 自动 daily JSON |
| `artifacts/risk_reports/` | 自动 risk 文本报告 |
| `artifacts/research_runs/report_failures/*.error` | 报告命令、退出码和真实 stderr |
| `artifacts/slo/` | SLO 记录 |

## 模块边界

```text
exchange → liquidity → features → alpha/research → app → settlement → reports
```

| 目录 | 职责 |
| --- | --- |
| `src/exchange/` | Binance/外部市场适配与数据协议 |
| `src/liquidity/` | 盘口引擎、分钟成交桶、health/snapshot HTTP 服务 |
| `src/features/` | K线、盘口、VP、十分钟和跨市场特征 |
| `src/alpha/` | Alpha 注册、阶段与规则评估 |
| `src/crowd_entry/` | 隔离的 Crowd Entry 状态机、模拟、显示和落盘 |
| `src/research/` | 定价、候选、Fusion、微观结构报告与治理 |
| `src/app/` | 运行时编排，不拥有业务规则 |
| `src/settlement/` | 固定边界任务、证据选择、持久化、ACK、健康和维护 |
| `src/main/` | Clap CLI 定义和命令分发 |

规则、状态机和模型应保持分离：规则回答“当前条件是否满足”，状态机回答“一个合约走到哪一步”，模型只输出概率或统计量；应用层只负责把它们连接起来。

## 十分钟结算与并发语义

### 固定合约

- Crowd Entry 在第一个有效正式信号时间冻结 `T0` 和触发价格。
- 目标时间固定为 `T0 + 600_000ms`，不是整点十分钟桶。
- 结算证据是目标边界后第一笔 aggTrade。
- `UP` 表示结算价高于触发价，`DOWN` 表示低于触发价；相等不强行归类。
- `max_settlement_lag_ms` 只决定结果是 timely 还是 `INVALID_LATE`，不会删除任务或缩短合约生命周期。

### 并发方式

系统并发的是“逻辑合约状态”，不是多个线程无序争抢同一文件：

- 当前观察窗口到达目标后立即把待结算工作交给 SQLite；
- 多个旧合约可以同时等待边界成交、投递或重试；
- 新研究窗口不需要等旧合约的迟到结果才重新武装；
- 旧合约结果按精确 `contract_id/signal_ts_ms/target_ts_ms` 更新，不能结算当前新合约；
- SQLite 使用事务推进任务，CSV/JSONL 仍由单一运行时所有者顺序追加。

设计细节见 [Crowd Entry 并发结算](docs/plans/2026-08-07-crowd-entry-concurrent-settlement-design.md) 和 [统一结算运维](docs/operations/settlement-kernel.md)。

## Settlement 运维

### 在线保留策略

实时程序只做小批量、索引支持的清理和被动 WAL checkpoint：

- 默认保留 7 天；
- 默认每 300 秒检查一次；
- 每批最多清理 1000 个已确认终态任务和旧 shadow 数据；
- 锁冲突或索引缺失时跳过本轮，不阻塞盘口；
- 启动阶段不执行 `quick_check`、`CREATE INDEX`、全表 count 或 `VACUUM`。

### Trace 与健康

```bash
./target/release/trading_system settlement-trace \
  --config config.yaml \
  --id '<settlement-or-trace-id>'

./target/release/trading_system daily-report --config config.yaml
```

重点观察 `pending`、`overdue`、`retry`、`quarantined` 和 `unacked`。迟到结果必须保留为显式 late/invalid 证据，不能被伪装成亏损。

### 离线维护与物理缩容

先停止所有实时服务，再执行：

```bash
./target/release/trading_system settlement-maintain \
  --config config.yaml \
  --retention-days 7 \
  --batch-size 1000
```

上面的命令会准备索引、分批清理、执行 `quick_check` 和 WAL checkpoint，但不会运行 `VACUUM`。需要物理缩小 SQLite 文件时，再显式增加 `--compact`：

```bash
./target/release/trading_system settlement-maintain \
  --config config.yaml \
  --retention-days 7 \
  --batch-size 1000 \
  --compact
```

`--compact` 需要停机，并应预留至少约等于当前数据库大小的额外磁盘空间。不要在实时盘口运行时执行，也不要手工删除 WAL/SHM 或直接修改 task/result 行。

## 配置重点

主配置为 `config.yaml`。`Config::load` 会在启动时进行语义校验，包括：

- timeout、刷新周期、窗口和保留参数必须为有效正值；
- 必需输出路径不能为空，拥有关系不能冲突；
- Alpha stage 不能重复注册同一策略；
- Settlement lane、Paper/Live 自动晋升和研究协议必须符合安全约束。

常用配置段：

| 配置段 | 作用 |
| --- | --- |
| `alpha` / `governance` | Alpha 分层、规则覆盖和治理阈值 |
| `liquidity` / `health` / `oi` | 盘口、feed freshness、OI 重试与 age |
| `polymarket` / `cross_market_probability` | Poly 采集与 XPA-10M |
| `ten_minute_pricing` / `ten_minute_candidate_mining` | 十分钟定价、校准和候选验证 |
| `poly_two_leg_research` | C1/C2 两腿、Fair/Fusion 与治理 |
| `microstructure_samples` / `microstructure_freeze` | 微观结构采样和冻结验证 |
| `settlement` | 数据库、lane、保留周期和批大小 |
| `crowd_entry_forecast` | OI freshness、Monte Carlo、固定结算延迟 |
| `research_outputs` / `daily_report` / `risk_reporting` | 报告目录和模板 |

## 常见问题

### 启动后长时间停在“构建 trading_system”

首次 release 编译可能需要一段时间。确认当前 worktree 中是否已经生成：

```bash
ls -lh target/release/trading_system
```

Settlement 启动不再主动扫描整库；如果编译已经结束但盘口仍未出现，检查 8787 端口和监督器状态，而不是先删除数据库。

### `Ctrl-C` 后看起来没有立即返回

这是 recorder、Settlement 和报告任务在排空。正常只按一次并等待宽限期；终端会依次打印停止和完成状态。只有确认长期无进展时才按第二次触发强制清理。

### Crowd Entry 一直显示“盘口不完整”

先检查：

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/health | python3 -m json.tool
```

重点看 `missing_feeds`、depth/aggTrade/bookTicker age、总延迟和 execution grade。OI 或 liquidation 单独降级不是基础盘口不完整的原因。

### OI 反复降级/恢复

当前设计由 Liquidity Service 统一持有最后成功 OI，并按 age 判断 freshness。若仍频繁变化，先确认 Crowd Entry 与 Liquidity Service 使用的是同一 checkout 的新二进制，再查看 `open_interest_age_ms` 和 `open_interest_last_error`。

### Polymarket TLS/EOF 或发现失败

Poly 采集有 WebSocket 重连、REST 回退和定期重新发现。错误只降级 Poly 研究上下文，不应卡住 Binance 盘口。持续失败时检查系统时间、网络/TLS 和 Gamma/CLOB 可达性。

### 报告没有落盘

查看 `artifacts/research_runs/report_failures/*.error`。文件记录失败阶段、窗口、退出码、完整命令和真实 stderr；报告失败不会终止核心采集。

### Settlement 数据库很大

实时小批量保留策略只释放逻辑记录，不保证文件立即变小。需要物理缩容时，按“离线维护与物理缩容”停服务后运行显式 `--compact`。

## 常用研究命令

```bash
# 单次或持续盘口显示
./target/release/trading_system liquidity --config config.yaml
./target/release/trading_system liquidity --config config.yaml --watch

# 十分钟与 Poly 两腿报告
./target/release/trading_system ten-minute-pricing-report --config config.yaml
./target/release/trading_system poly-two-leg-report --config config.yaml

# 从不可变数据集训练 Internal，并可选训练独立 Lead5m 研究挑战模型
./target/release/trading_system ten-minute-m0-train \
  --config config.yaml \
  --dataset-dir artifacts/research_runs/<core-dataset-id> \
  --lead5m-dataset-dir artifacts/ten_minute_m0/lead5m/<lead5m-dataset-id> \
  --lead5m-model artifacts/research_runs/lead5m-model.json \
  --lead5m-audit artifacts/research_runs/lead5m-audit.json

# 跨市场概率汇总
./target/release/trading_system cross-market-probability-report --config config.yaml

# Paper 风险、日报和运行汇总
./target/release/trading_system risk-report --config config.yaml --source paper
./target/release/trading_system daily-report --config config.yaml
./target/release/trading_system ops-report --config config.yaml
```

完整命令和参数以以下输出为准：

```bash
./target/release/trading_system --help
./target/release/trading_system <subcommand> --help
```

## 测试与开发

修改 Rust、脚本或配置后，至少运行：

```bash
cargo fmt --check
cargo test --all --no-fail-fast
cargo build --release

bash -n \
  scripts/start_all_research.sh \
  scripts/start_all_strategy_research.sh \
  scripts/start_services.sh \
  scripts/start_clean_research.sh \
  scripts/start_polymarket_probability.sh
```

不要用测试通过替代实时 health 检查，也不要用终端“看起来正常”替代 Settlement trace 和落盘验证。

## 研究与设计文档

- [系统架构图](docs/trading-system-architecture.mmd)
- [Settlement Kernel 运维](docs/operations/settlement-kernel.md)
- [Alpha 策略升级](docs/plans/2026-06-18-alpha-strategy-upgrade.md)
- [全策略研究会话](docs/plans/2026-07-20-all-strategy-research-design.md)
- [十分钟定价设计](docs/plans/2026-07-22-ten-minute-pricing-v1-design.md)
- [Poly 两腿 Bayesian Fusion](docs/plans/2026-07-24-polymarket-two-leg-bayesian-fusion-design.md)
- [统一结算基础设施](docs/plans/2026-07-29-unified-settlement-infrastructure-design.md)
- [运行稳定性与非阻塞维护](docs/plans/2026-08-07-runtime-stability-hardening-design.md)
- [共享 Open Interest](docs/plans/2026-08-07-shared-open-interest-design.md)
- [Crowd Entry 信号相对结算](docs/plans/2026-08-03-crowd-entry-signal-relative-settlement-design.md)
- [Crowd Entry 并发结算](docs/plans/2026-08-07-crowd-entry-concurrent-settlement-design.md)
- [Crowd Entry 身份恢复](docs/plans/2026-08-07-crowd-entry-identity-recovery-design.md)
- [Monte Carlo 概率标签](docs/plans/2026-08-07-monte-carlo-probability-label-design.md)
- [研究：E3R Wave Alpha](docs/research/e3r-wave-alpha.md)
- [研究：R2S-HQ Short Alpha](docs/research/r2s-hq-short-alpha.md)

README 只保留当前运行与维护事实。历史实验、候选推导和实施过程继续保存在 `docs/research/` 与 `docs/plans/`，避免把旧设计误当成当前生产语义。
