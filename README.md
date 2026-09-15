# BTC Event Contract Research System

面向 BTCUSDT 永续合约与公开事件合约的实时市场数据、概率研究、路径风险和统一结算系统。

**当前版本：`v0.3.0-research` · GitHub Pre-release · RESEARCH ONLY · 默认 NO TRADE**

系统采集 Binance 盘口、逐笔成交、K 线、持仓量与清算流，并结合 Polymarket 公开报价，形成可追溯的实时特征、固定十分钟预测、Future OOS 样本和结算证据。默认配置为 `dry_run: true`；研究模型不会因为概率较高而自动晋升到 Paper 或 Live。

> 项目中的 `+0.8R / -1R` 是统一研究收益口径，不代表交易所保证的真实成交收益。Settlement Kernel 负责结算和证据投递，不负责下单。任何真实执行都必须同时通过策略权限、运行配置和人工批准。

## 安全边界

Alpha 第二批调整：R2S-ST-FAR 已退休归档，旧配置无法重新注册；R2S-HQ 与 S2C-SHORT-OI-DEPTH-CVD 仅保留显式研究/离线能力，不在默认 Live、Paper 或 Research 集合。默认配置仅保留 MSR-REV-LONG 的 Paper 登记；无配置的 Alpha 注册器为空。历史数据、模型、底层特征不删除，详见[退休说明](docs/refactor/retired/2026-09-04-alpha-phase-two/README.md)。

| 层级 | 含义 | 默认行为 |
| --- | --- | --- |
| Research | 采样、训练、校准、路径推演、回测和 Future OOS | 只写研究数据，不改变实时决策 |
| Paper | 按固定事件合约登记、跟踪和结算 | 不发送真实订单 |
| Live | Alpha Registry 允许进入实时决策评估的层级 | 默认仍被 `dry_run: true` 阻止真实执行 |

以下能力明确保持 Research-only：M0/M2/M3/M4、Path Risk、Crowd Entry、XPA-10M、Poly 2×5m、Binance Fair、Cross-market Fusion、Frozen Validation 和 Microstructure 研究。模型只有在校准、Future OOS、覆盖率和发布门禁都通过后，概率数字才有资格被视为可验证概率；“模型已加载”不等于“模型已发布”。

## v0.3.0-research 重点

- `trading-core / trading-infra / trading-runtime / trading-research` 分层已落地，Runtime 不再反向依赖 Research。
- M2/M3 定价与原始 Path Risk 可由冻结联合概率候选统一输出 Future OOS 概率、结算对比和累计质量。
- Liquidity Wall V2.1 使用真实连续 BPS、非等距累计金额拓扑、多尺度密度显著性和连续三次拓扑快照确认。
- 墙、流动性真空、成交、撤单与补回只作为结构事实采集；本版本未把墙事实加入联合概率，也不产生交易信号。
- Settlement Kernel 继续负责幂等结算、证据投递、重试和审计，不负责下单。

## 当前架构

项目已经从单一大 crate 拆成有明确依赖方向的 Cargo Workspace：

```text
                       ┌────────────────────┐
                       │    trading-core    │
                       │ 纯事实 / 数学 / 协议 │
                       └─────────▲──────────┘
                                 │
                       ┌─────────┴──────────┐
                       │   trading-infra    │
                       │ 接入 / 存储 / Kernel │
                       └──────▲────────▲────┘
                              │        │
                 ┌────────────┘        └────────────┐
        ┌────────┴────────┐               ┌─────────┴────────┐
        │ trading-runtime │               │ trading-research │
        │ 实时状态与生命周期 │               │ 训练、OOS 与报告  │
        └────────▲────────┘               └─────────▲────────┘
                 │                                  │
        ┌────────┴────────┐               ┌─────────┴────────┐
        │ trading_system  │               │ trading_research │
        │   实时 CLI      │               │    研究 CLI      │
        └─────────────────┘               └──────────────────┘
```

| 层 | 当前职责 | 禁止事项 |
| --- | --- | --- |
| `trading-core` | 方向、窗口、领域事实、概率原语、协议、冻结模型推理 | 网络、SQLite、终端、Runtime/Research 依赖 |
| `trading-infra` | Binance/Polymarket 接入、CSV/JSON/JSONL/SQLite、归档、锁、Settlement Kernel | 依赖 Runtime 或 Research |
| `trading-runtime` | App、Liquidity、Crowd Entry、实时显示、重连、心跳、进程生命周期 | 反向依赖 Research 实现 |
| `trading-research` | 数据集、重建、训练、校准、bootstrap、OOS、回测、治理和报告 | 导入 Runtime 实现或改变实时决策 |
| 根包 | 两个独立 CLI、实时命令路由和旧研究命令迁移提示 | 隐式跨 CLI 转发或重新成为业务逻辑所有者 |

共享的纯数学、事实和冻结协议归入 Core；共享持久化、文件锁和外部接入归入 Infra。Runtime 与 Research 可以共同依赖 Core/Infra，但不能互相反向依赖。

完整架构图见 [系统架构图](docs/trading-system-architecture.mmd)，重构基线与里程碑见 [分层重构进度](docs/refactor/2026-08-17-baseline-and-progress.md)。

## 构建两个二进制

在项目根目录分别构建：

```bash
# 实时 Runtime、Liquidity、Crowd Entry 与 Settlement 运维
cargo build --release --bin trading_system

# 训练、校准、M2/M3/M4、Path Risk、OOS 与研究报告
cargo build --release --bin trading_research --features research-cli
```

生成路径：

```text
target/release/trading_system
target/release/trading_research
```

`trading_system <旧研究命令>` 的兼容转发已退休：返回退出码 2 和迁移提示，不启动其他程序。研究命令请直接使用 `trading_research <命令>`；通过 Cargo 调用时使用 `cargo run --features research-cli --bin trading_research -- <命令>`。`trading_system --help` 只显示 Runtime/运维命令，即使研究二进制不存在也能独立使用。

研究脚本使用 `TRADING_RESEARCH_BIN_PATH`（或各脚本的 `--binary`）指定研究程序；`TRADING_SYSTEM_BIN_PATH` 只用于 Runtime，M2 shadow 不再将它作为研究程序的回退值。模型、历史数据读取器和研究功能未删除。

每个 Git worktree 都有自己的 `target/`。切换 worktree 后必须在当前 checkout 构建，不能假设另一个目录的二进制存在。

## 快速启动

### 1. 联合概率 Future OOS（当前主要研究看板）

```bash
cd /Users/dongqing/trading_system
bash scripts/start_ten_minute_joint_probability_live.sh
```

该入口一键监督 Liquidity、M2/M3、原始 Path Risk、联合观察和联合概率 Future OOS，终端只显示联合概率、当前窗口、结算结果与累计质量。默认 artifact、状态目录和输出目录可以通过脚本参数或对应环境变量覆盖。

当前联合概率只使用冻结的 M2/M3 与 Path Risk 输入。墙 V2.1 会在同一运行上下文中采集结构事实，但只记录摘要，不改变现有联合概率；任何输入缺失、陈旧、时间错配或身份变化都失败关闭。

### 2. 完整研究会话

```bash
bash scripts/start_all_research.sh \
  --config config.yaml \
  --bind 127.0.0.1:8787
```

这个入口组合并监督 Liquidity、Alpha、Polymarket、十分钟研究、微观结构、候选验证和报告任务。它负责单实例、健康检查、异常恢复和退出排空。详细输出写入各自的 `logs/` 与 `artifacts/`，终端只显示当前生命周期摘要。

### 3. Runtime、Liquidity 与 Alpha

```bash
bash scripts/start_services.sh \
  --config config.yaml \
  --bind 127.0.0.1:8787 \
  --release
```

默认保持 dry-run。不要为了“看到实时数据”传入 `--live`；盘口、研究采集和结算在 dry-run 下都会运行。

### 4. M2/M3 十分钟实时看板

```bash
bash scripts/start_ten_minute_pricing_display.sh \
  --config config.yaml \
  --bind 127.0.0.1:8787
```

看板优先连接已运行的研究后端，并显示窗口开始、M2/M3 出数、倒计时以及预测和结算对比。只有明确希望由当前终端接管并重启后端时才增加 `--restart-backend`。

### 5. M4 Future OOS

先构建 `trading_research` 并确保 M2/M3 Future OOS 状态正在更新：

```bash
bash scripts/start_ten_minute_m4_future_oos.sh \
  --binary target/release/trading_research \
  --source-dir logs/ten_minute_m2_future_oos_v3 \
  --model artifacts/research_runs/<m4-run>/m4_dual_head_blended_model_v3.json \
  --output-dir logs/ten_minute_m4_future_oos_v1
```

该脚本不接受 `--config`。M4 读取已经冻结的 M2/M3 事件和指定模型，只做 Future OOS 预测、结算与紧凑展示。

### 6. Path Risk V2 原始路径 Live OOS（无后置校准）

`config.yaml` 中必须启用 `liquidity.path_risk_v2_feature_tape_enabled: true`：

```bash
bash scripts/start_path_risk_v2_raw_oos.sh \
  --config config.yaml \
  --liquidity-binary target/release/trading_system \
  --binary target/release/trading_research \
  --candidate-dir artifacts/research_runs/<eligible-path-risk-v2-candidate> \
  --output-dir /Users/dongqing/trading_system/logs/ten_minute_path_risk_v2_raw_future_oos_v2
```

这个入口只负责 Path Risk 所需的最小 Liquidity 特征生产器和 Future OOS。已有健康的 `:8787` 服务会被复用；上游长期失效或特征带过期时会停止 OOS，禁止无数据空轮询。

当前入口使用 `ten-minute-path-risk oos-raw-v2`，预测、结算对比及发布指标均来自原始 P50/P80/P95，不再应用后置覆盖校准。复用冻结模型的原始参数和波动状态边界，不重新训练。首次启动从下一个完整十分钟窗口开始；不补录历史预测，不覆盖旧目录。新样本计数从零开始。

旧协议可通过 `ten-minute-path-risk oos-v2 status --output-dir <旧目录>` 只读审计，旧 CLI 的 init/update 已停用。升级时由操作者在旧终端按 Ctrl-C 结束旧实例，再运行新入口；不要对同一输出目录重复启动。

### 6.1 Path Structure RAW V2 实时路径事实采集

推荐使用一键入口。它只组合 Liquidity（同时持续生成 Wall V2 事实）与 Path Structure RAW V2；不会启动 Path Risk、M2/M3、定价、联合概率、Alpha 或交易任务：

```bash
TRADING_RUNTIME_ROOT=/Users/dongqing/trading_system \
bash scripts/start_ten_minute_path_structure_live.sh
```

等待上游达到 execution-grade 后，终端只展示真实路径生命周期。采集器从下一个完整 T0 开始，冻结 T0 结算线，逐秒记录实际成交价格、路径距离和主动成交结构，并在 T0+600 秒生成路径标签；不补录启动前的残缺窗口。按一次 Ctrl-C 会安全关闭该入口拥有的全部后台进程。

若 Liquidity 与 Path Risk 已由其他终端管理，也可以单独启动采集器：

```bash
cargo build --release -p trading-research --bin ten_minute_path_structure_raw_oos

bash scripts/start_ten_minute_path_structure_raw_oos.sh
```

单用途脚本不会启动、停止或重启任何上游，需要预先存在健康的 Liquidity。独立 V2 输出位于 `logs/ten_minute_path_structure_raw_future_oos_v2/`；旧 V1 文件保留为历史审计数据，但不得混入 RAW V2 训练集。

当前版本不训练模型、不读取流动性墙，也不改变 Path Risk 或联合概率。300 个完整窗口仅允许探索，达到 1,000 个可训练结算且低/中/高波动状态各不少于 100 个后，才允许开始严格时间折训练。

### 6.2 BTC 期权公开行情研究

BTC Options V1 是完全独立的确定性行情观察器。默认以 Deribit 公共 BTC 期权为主源；Binance 期权采集器只作为显式兼容入口和历史参照。它不会启动 Alpha、M2/M3、Path、Liquidity Wall、联合概率或交易任务：

```bash
cd /Users/dongqing/trading_system
bash scripts/start_btc_options_research.sh
```

程序首次运行会自动构建缺失或落后于源码的 Release 二进制。Deribit 主源只订阅剩余期限不超过 24 小时的 BTC 期权：全合约 100ms Ticker、全市场逐笔成交、BTC 指数价格，以及按 Gamma-OI 和距现价选择的有限盘口集合。终端通过固定六行面板显示数据来源、北京时间、BTC 标的价格、最大 OI 聚集行权价及 Call/Put/总量、最大 Gamma-OI 聚集行权价、距现价 BPS、25Δ Put-Call 偏斜和 Put/Call OI/成交量比。结构结论使用可审计规则输出 `偏看涨/中性/偏看跌/证据冲突/数据不足`；聚集位置本身不作为方向证据，也不伪装成预测概率。所有输出均为 `RESEARCH ONLY · NO TRADE`。

Deribit 数据默认写入 `logs/btc_options_deribit_v1/`，账本和合约目录显式记录 `venue=deribit`，不会追加到 Binance 文件。屏幕默认每 5 秒刷新，研究快照默认每 30 秒压缩保存；成交逐笔保存。无效值和缺失 Greeks/OI 保持缺失，不伪造成 0。WebSocket 断开后有限退避重连，并用公共历史成交接口重叠回补、按合约成交序列去重。需要代理时使用 `--proxy http://127.0.0.1:端口` 或 `HTTPS_PROXY`。单次 REST 连通性检查可运行：

```bash
bash scripts/start_btc_options_research.sh --once
```

如需推送到 Telegram 群，先用 BotFather 创建机器人、将机器人加入你的群，然后在同一终端设置 Bot Token 和群 Chat ID。两项均已设置时自动启用：Deribit 官方 Block Trade 和经验识别普通大单即时推送；期权结构摘要严格按北京时间每十分钟推送一次。历史回补成交不会重复推送。Token 不会写入研究数据、命令行或日志；未设置时采集器照常运行但不会推送：

```bash
export TELEGRAM_BOT_TOKEN='从 BotFather 获取的 Token'
export TELEGRAM_CHAT_ID='你的群 Chat ID'
bash scripts/start_btc_options_research.sh
```

Telegram 暂时不可用、限速或超时时，消息会在后台重试；永久请求错误会记录到 `logs/btc_options_deribit_v1/telegram_outbox.v1.jsonl`。Deribit 行情采集不等待 Telegram 网络。该功能仅发送研究行情，始终是 `RESEARCH ONLY · NO TRADE`。

如需运行保留的 Binance 兼容采集器，必须明确指定：

```bash
bash scripts/start_btc_options_research.sh --source binance
```

### 7. M2/M3 + Path Risk 联合观察

先分别启动并确认 M2/M3 与原始 Path Risk V2 Future OOS 正在更新，再构建独立读取器：

```bash
cargo build --release -p trading-research --bin ten_minute_joint_shadow

bash scripts/start_ten_minute_joint_shadow.sh \
  --m2-dir /Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v3 \
  --path-risk-dir /Users/dongqing/trading_system/logs/ten_minute_path_risk_v2_raw_future_oos_v2 \
  --output-dir /Users/dongqing/trading_system/logs/ten_minute_joint_shadow_v1
```

该命令只读上游状态，不启动、停止或重启 M2/M3、Path Risk、Liquidity、Polymarket 和交易 Runtime。它严格按同一十分钟窗口拼接四路输入，保留原始概率和 P50/P80/P95，输出定价关系、路径几何与结算线暴露，并在结算后显示预测/实际对比。联合观察本身不生成概率；冻结联合概率候选由第1节的一键入口独立进行 Future OOS。输入过期、缺失或身份变化会明确失败关闭。

### 8. Crowd Entry 十分钟概率

先保持 Liquidity Service 正常，再运行：

```bash
./target/release/trading_system crowd-entry-forecast \
  --config config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir logs/crowd_entry_probability_v1
```

Crowd Entry 的最终方向是固定结算概率，不是激活分布：

```text
主方向           UP（看涨）57.6%
对手方向         DOWN（看跌）42.4%
主方向置信区间   UP 55.3%–59.7%
概率状态         研究概率 · 未校准 · 非实盘指令
```

`散户激活分布` 只描述 Monte Carlo 路径中 LONG/SHORT/未激活的比例；路径机制也不能替代最终 UP/DOWN 结算概率。

### 9. Polymarket 公开概率采集

```bash
bash scripts/start_polymarket_probability.sh \
  --config config.yaml \
  --release
```

采集器使用公开 Market Channel，不需要 API key。未显式传入 `--asset-id` 时使用配置中的静态资产或市场发现设置。

### 10. 查看 Liquidity 与墙 V2 状态

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/health | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v1/liquidity/snapshot | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v2/liquidity/snapshot | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v2/liquidity/events | python3 -m json.tool
```

V1 health/snapshot 是通用 Liquidity 运行接口；V2 snapshot/events 是墙体、真空区域和证据生命周期接口。二者职责不同，不能把 V2 墙协议缺失理解为基础行情断流。

停止前台会话时按一次 `Ctrl-C` 并等待 recorder、Kernel 和报告任务排空。第二次 `Ctrl-C` 只用于确认后台长期没有退出进展时的强制清理。

## 当前管道与所有权

| 管道 | 主要输入 | 生命周期与输出所有者 | Readiness / 发布门禁 | 真实交易影响 |
| --- | --- | --- | --- | --- |
| Liquidity / Order Book | Binance depth、aggTrade、bookTicker | Runtime + Infra；`:8787` health/snapshot、盘口和流特征 | feed、age、延迟、置信度、execution grade | 为 Alpha 提供门控；自身不下单 |
| Open Interest | Binance OI | Liquidity Service 独占刷新并保留最后成功点 | observed、fresh、age、last error | 研究特征，不阻塞基础盘口 |
| Liquidation | Binance forceOrder | Runtime 实时状态 | observed、fresh、idle timeout | 可选特征，不阻塞基础盘口 |
| Alpha Registry | K线、盘口、流、VP、OI | Runtime 状态；Kernel 结算 | Research/Paper/Live 分层及多重执行许可 | 默认 dry-run |
| M0/M2/M3 | 十分钟基础特征、距离、波动率、动量 | Research 数据集、冻结模型、Future OOS | 时间因果、Brier、Log Loss、AUC、ECE、覆盖率 | Research-only |
| M4 | 已冻结的 M2/M3 双阶段事件 | Research 双头融合与独立 OOS | 完整双阶段事件、同时间戳公平对照 | Research-only |
| Path Risk V2 | 价格变化、成交与主动买卖流、M0 剩余波动；当前模型不使用流动性墙 | Runtime 生成因果特征带；Research 训练/OOS | 原始路径 pinball 改善、分位覆盖、波动状态覆盖、Future OOS | Research-only |
| Joint Probability | 同窗口 M2/M3 概率与原始 Path Risk 路径几何 | Research 冻结候选、Future OOS、结算和累计质量 | 四路输入完整、新鲜、时间一致、身份固定 | Research-only |
| Liquidity Wall V2.1 | depth@100ms、bookTicker、aggTrade 与真实连续 BPS | Runtime 确定性拓扑、墙生命周期、V2 API；Infra 永久分区存储 | 序列连续、源新鲜、多尺度低密度、连续三次拓扑确认 | 结构事实，不直接产生信号 |
| Crowd Entry | Liquidity snapshot、成交流、共享 OI | Runtime 独立状态、Monte Carlo、CSV/JSONL/SQLite | 完整盘口、固定边界、校准状态 | Research-only |
| Polymarket Collector | Gamma/CLOB WS 与 REST | Runtime 公共概率带和最新报价 | quote age、spread、严格 as-of | 只提供研究上下文 |
| XPA-10M / Poly 2×5m | Poly 概率、Binance fair、连续两腿 | Research 样本、Markov/Fusion 与治理 | 精确合约时钟、未来窗口、ECE、CI、edge | Research-only |
| Microstructure | depth lifecycle、CVD、queue、VP | Runtime/Infra 采样；Research markout 与报告 | 独立聚类、冻结后验证、时段和波动分层 | 不自动晋升 |
| Settlement Kernel | 各 Runtime 管道登记的固定边界任务 | Infra SQLite WAL、投递、ACK、trace | 首个边界后证据、幂等、late/retry/quarantine | 只结算，不下单 |
| Daily / Risk / Ops | Paper outcomes、SLO、pending、Kernel health | Research 报告 | 报告失败隔离并可重试 | 不影响实时采集 |

## Liquidity readiness 与数据健康

`high_confidence_ready=true` 需要同时满足：

- order book 为 `Ready`；
- data confidence 为 `High`；
- snapshot 和 latency 都达到 execution grade；
- depth、aggTrade、bookTicker 没有必要 feed 缺失；
- 总延迟不超过 `liquidity.max_signal_latency_ms`；
- 盘口 age 不超过 `liquidity.max_orderbook_age_ms`。

OI 和 liquidation 不参与基础盘口门槛。它们暂时 stale 或尚未出现时，只降级各自特征，不能把真实 depth/aggTrade/bookTicker 误判为不完整。

| 健康字段 | 含义 |
| --- | --- |
| `high_confidence_ready` | 基础盘口是否满足高置信执行级要求 |
| `missing_feeds` | 缺失的必要 feed |
| `latest_execution_grade` | 最新快照是否达到执行级 |
| `max_total_latency_ms` / `max_orderbook_age_ms` | 当前最大链路延迟和盘口年龄 |
| `trade_flow_ready` / `depth_pressure_ready` | 成交流和深度压力是否可用 |
| `open_interest_observed/fresh/age_ms/last_error` | OI 观测、时效和最近错误 |
| `liquidation_feed_observed/fresh/age_ms/status_reason` | 清算流观测、时效和状态 |

Volume Profile 的 10m、1h、4h 和 24h 各自要求完整覆盖，不会用短窗口冒充长窗口 ready。长窗口预热不阻止基础盘口，只阻止依赖该窗口的策略条件。

## 十分钟预测与结算语义

不同研究管道必须明确自己的时间合同：

- M2/M3/M4 使用固定十分钟窗口及各自冻结的阶段出数时间；
- Path Risk 在同一目标窗口内预测未来路径分位数，并按固定目标边界验证；
- Crowd Entry 在首次有效正式信号冻结 `T0` 和触发价，目标为 `T0 + 600_000ms`；
- 结算证据使用目标边界后的第一笔合格 aggTrade；
- `UP` 表示结算价高于基准价，`DOWN` 表示低于基准价，相等不得强行二分类；
- 迟到证据保留为 late/invalid，不能伪装成输赢；
- 新窗口不需要等待旧任务投递完成，旧结果通过精确事件身份回写，不能污染当前窗口。

模型概率、路径机制、激活概率和最终方向必须分别持久化和展示，不能用其中一个字段替代另一个字段。

## 数据与输出

所有相对路径以项目根目录为基准，实际值以 `config.yaml`、脚本参数和冻结 artifact 为准。

### Runtime 与市场数据

| 路径 | 内容 |
| --- | --- |
| `logs/current_liquidity_health.json` | 监督器缓存的 Liquidity 健康状态 |
| `logs/current_liquidity_snapshot.json` | 最新盘口快照 |
| `logs/decisions.jsonl` | Alpha 决策日志 |
| `logs/liquidity_readiness.jsonl` | 盘口门控变化 |
| `logs/depth_delta_tape_v3.csv` | 深度 add/cancel/execute 行为带 |
| `logs/microstructure_state_samples_v4.csv` | 微观结构状态样本 |
| `logs/microstructure_markouts_v4.csv` | 多 horizon markout |
| `logs/path_risk_v2_feature_tape_v1.csv` | Path Risk V2 实时因果特征 |
| `logs/path_risk_v2_settlement_tape_v1.csv` | Path Risk V2 路径结算证据 |

### 十分钟模型与 OOS

| 路径 | 内容 |
| --- | --- |
| `logs/ten_minute_pricing_samples_v4.csv` | 十分钟定价采样 |
| `logs/ten_minute_pricing_markouts_v4.csv` | 固定窗口结果 |
| `logs/ten_minute_m2_future_oos_v3/` | M2/M3 Future OOS 状态、预测和报告 |
| `logs/ten_minute_m4_future_oos_v1/` | M4 独立 Future OOS 生命周期 |
| `logs/ten_minute_path_risk_v2_raw_future_oos_v2/` | 原始路径 Future OOS；独立 V2 身份、预测和结算 |
| `logs/ten_minute_joint_shadow_v1/` | M2/M3 + 原始 Path Risk 联合影子状态与质量报告；无联合概率 |
| `logs/ten_minute_joint_probability_future_oos_v1/` | 冻结联合概率 Future OOS 预测、结算、状态与累计质量 |
| `logs/btc_options_deribit_v1/` | Deribit 主源的 BTC 24h 期权目录、压缩结构快照、成交事实和恢复状态 |
| `logs/btc_options_research_v3/` | Binance 期权兼容账本；独立历史参照，不与 Deribit OI 合并 |
| `logs/ten_minute_path_risk_v2_future_oos_v1/` | 历史双值 OOS；保留只读审计，不混入新版 |
| `artifacts/research_runs/` | 不可变训练、校准、模型和审计产物 |

部分历史兼容文件名仍包含 `shadow`，表示旧 schema/路径可继续读取，不代表 Runtime 仍有可执行的 Legacy/Shadow 结算模式。

### Polymarket、Crowd Entry 与控制面

| 路径 | 内容 |
| --- | --- |
| `logs/polymarket_probability_tape_v1.csv` | Polymarket 原始公开概率带 |
| `logs/polymarket_latest_quotes_v2.json` | 最新公开报价 |
| `logs/polymarket_research_context_v2.csv` | 严格 as-of 研究上下文 |
| `logs/poly_two_leg_samples_v4.csv` / `logs/poly_two_leg_markouts_v4.csv` | Poly 两腿样本与结果 |
| `logs/crowd_entry_probability_v1/` | Crowd Entry 预测、路径、结算和状态 |
| `logs/settlement_control_v1.sqlite3` | 主 Runtime Settlement Kernel 控制面 |
| `logs/liquidity_wall_v2/` | 墙 V2.1 拓扑与生命周期不可变分区、manifest 和校验和 |
| `artifacts/daily_reports/` / `artifacts/risk_reports/` | 日报与风险报告 |
| `artifacts/slo/` | SLO 证据 |

模型、长期样本、SQLite、唯一归档和未跟踪研究数据都不是可随意删除的构建缓存。清理磁盘时应优先处理可重建的 `target/debug` 与 incremental 产物。

## Settlement 运维

### Trace 与健康

```bash
./target/release/trading_system settlement-trace \
  --config config.yaml \
  --id '<settlement-or-trace-id>'

./target/release/trading_system settlement-check \
  --config config.yaml
```

重点观察 `pending`、`overdue`、`retry`、`quarantined` 和 `unacked`。运行时仅进行小批量、索引支持的保留清理和被动 WAL checkpoint，不在启动路径执行全库扫描或 `VACUUM`。

### 离线维护

先停止全部实时和研究进程，再运行：

```bash
./target/release/trading_system settlement-maintain \
  --config config.yaml \
  --retention-days 7 \
  --batch-size 1000
```

需要物理缩小 SQLite 时才显式增加 `--compact`。压缩前必须验证备份和可用磁盘空间；不要手工删除 WAL/SHM，也不要删除未确认、待结算、重试、隔离或缺乏确认结果的记录。

详见 [Settlement Kernel 运维](docs/operations/settlement-kernel.md)。

## 常用研究命令

研究命令优先使用专用二进制：

```bash
# 查看研究 CLI
./target/release/trading_research --help

# 十分钟模型与路径模型
./target/release/trading_research ten-minute-m2 --help
./target/release/trading_research ten-minute-m4 --help
./target/release/trading_research ten-minute-path-risk --help

# 报告与治理
./target/release/trading_research ten-minute-pricing-report --config config.yaml
./target/release/trading_research poly-two-leg-report --config config.yaml
./target/release/trading_research cross-market-probability-report --config config.yaml
./target/release/trading_research risk-report --config config.yaml --source paper
./target/release/trading_research daily-report --config config.yaml
./target/release/trading_research ops-report --config config.yaml
```

实时和运维命令使用：

```bash
./target/release/trading_system --help
./target/release/trading_system liquidity --config config.yaml --watch
./target/release/trading_system crowd-entry-forecast --help
./target/release/trading_system settlement-check --help
```

## 常见问题

### 启动后一直停在构建

分别确认当前 worktree 的二进制：

```bash
ls -lh target/release/trading_system target/release/trading_research
```

Runtime 默认构建不会生成 Research 二进制；后者必须带 `--features research-cli`。编译完成但盘口仍无数据时，检查 `:8787` health 和 feed age，不要先删除数据库或锁文件。

### M2/M3 看板一直等待后台

看板默认尝试复用现有后端。如果 health 不可用、状态文件不再更新或确实需要当前终端接管，再使用 `--restart-backend`。不要同时启动多个写同一 OOS 目录的进程。

### M3 显示 `stale_snapshot`

表示 M3 阶段没有找到满足时间、freshness、execution grade 和因果约束的快照。它是失败关闭，不是自动判断 DOWN/UP；应先检查快照时间、源服务和门限配置。

### Path Risk 只有倒计时但没有预测

先确认特征带持续增长、配置已启用 Path Risk V2 tape、冻结 candidate 通过历史资格校验，并等待 M0 剩余波动率完成预热。脚本检测到上游长期失效时会停止，而不是持续制造空轮询。

### 发现 `.lock` 已存在

先确认是否已有同目录写入进程。锁用于防止两个生命周期同时写同一状态；只有确认记录进程已经死亡后，才允许由支持的恢复逻辑接管。不要在进程仍运行时手工删除锁。

### Crowd Entry 一直显示盘口不完整

查看 Liquidity health 的 `missing_feeds`、depth/aggTrade/bookTicker age、总延迟、置信度和 execution grade。OI 或 liquidation 单独降级不是基础盘口不完整的原因。

### Polymarket 报价陈旧或连接重启

检查 quote age、系统时间、网络/TLS、Gamma/CLOB 可达性以及市场是否仍活跃。Poly 失败只降级跨市场研究，不应阻塞 Binance Liquidity。

### Settlement 数据库变大

在线保留只释放逻辑记录，不保证文件立即缩小。需要物理缩容时必须停机、备份并显式运行 `settlement-maintain --compact`。

## 测试与开发

默认 Runtime 构建与完整 Research 构建分开验证：

```bash
cargo fmt --check
cargo check --workspace --all-targets

# 默认 Runtime/Workspace；需要研究 CLI 的集成测试会按 feature 正确分层
cargo test --workspace --all-targets

# 构建并执行 Research CLI、训练与 OOS 命令测试
cargo test --workspace --all-targets --all-features
```

启动脚本修改后至少执行：

```bash
bash -n scripts/start_all_research.sh
bash -n scripts/start_services.sh
bash -n scripts/start_ten_minute_pricing_display.sh
bash -n scripts/start_ten_minute_m4_future_oos.sh
bash -n scripts/start_path_risk_v2_live_oos.sh
bash -n scripts/start_polymarket_probability.sh
```

不要用测试通过替代实时 health、Future OOS 和 Settlement 落盘检查，也不要用终端“看起来正常”替代概率质量与发布门禁。

## 当前设计与运维文档

- [系统架构图](docs/trading-system-architecture.mmd)
- [分层重构基线与进度](docs/refactor/2026-08-17-baseline-and-progress.md)
- [基础设施统一报告](docs/refactor/2026-08-18-infrastructure-consolidation-report.md)
- [Settlement Kernel 运维](docs/operations/settlement-kernel.md)
- [M2 Future OOS 设计](docs/plans/2026-08-13-ten-minute-m2-future-oos-v2-design.md)
- [M4 固定窗口 Future OOS 设计](docs/plans/2026-08-17-m4-fixed-window-future-oos-design.md)
- [Path Risk V2 Live OOS 设计](docs/plans/2026-08-25-path-risk-v2-live-oos-launcher-design.md)
- [M2/M3 概率重建计划](docs/plans/2026-08-25-ten-minute-m2-m3-probability-rebuild.md)
- [M2/M3 + Path Risk 联合影子设计](docs/plans/2026-08-30-ten-minute-pricing-path-joint-shadow-design.md)
- [流动性真空区域 V2 设计](docs/plans/2026-09-01-liquidity-vacuum-regions-design.md)
- [流动性真空 V2.1 确认计划](docs/plans/2026-09-02-liquidity-vacuum-confirmation-v21.md)
- [Crowd Entry 并发结算设计](docs/plans/2026-08-07-crowd-entry-concurrent-settlement-design.md)
- [Crowd Entry 信号相对结算设计](docs/plans/2026-08-03-crowd-entry-signal-relative-settlement-design.md)
- [统一 OOS 生命周期计划](docs/plans/2026-08-18-oos-lifecycle-consolidation-implementation-plan.md)
- [README 当前系统重写设计](docs/plans/2026-08-26-readme-current-system-refresh-design.md)

历史实验、已经退休的模块和迁移过程保留在 `docs/research/`、`docs/plans/` 与 `docs/refactor/retired/`。README 只描述当前受支持的运行与维护事实，避免把旧实验误当成现行策略语义。
