<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/fbcd-wordmark-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/fbcd-wordmark-light.svg">
    <img src="assets/brand/fbcd-wordmark-light.svg" width="920" alt="FBCD — Event Horizon Research Infrastructure">
  </picture>
</p>

<h1 align="center">Trading System</h1>

<p align="center"><strong>v0.4.0-research · RESEARCH ONLY · NO TRADE</strong></p>

面向 BTCUSDT 永续合约与公开事件合约的本机实时研究系统。项目把市场接入、实时状态、科学计算、研究训练、结算和诊断拆成独立边界，目标是持续采集可审计事实，并在不干扰行情热路径的前提下快速定位数据、计算和模型问题。

> **RESEARCH ONLY · NO TRADE**
> 主分支默认 `dry_run: true`。研究概率、路径标签和结构事实都不是交易指令；任何真实执行都必须经过独立的策略许可、运行配置和人工批准。

## 主分支当前状态

当前 `main` 已具备以下基础设施：

- 四个职责明确的 Workspace crate：`trading-core`、`trading-infra`、`trading-runtime`、`trading-research`。
- Binance 高频行情以 WebSocket 为主；五条核心行情流先进入按流隔离、可校验和重放的 Raw Tape，业务层只消费已经同步到磁盘的帧；所有 Binance REST 请求统一经过本机共享网关。
- Liquidity Service 聚合订单簿、主动成交、OI、清算流、微观结构和 Wall V2 事实，并通过健康接口暴露可用性。
- Path Structure RAW V2 按独立十分钟窗口采集真实路径和结算标签。
- Settlement Kernel 提供持久化、幂等结算、重试、ACK 和审计链路。
- 统一 Observability 为每个进程和模块生成结构化 JSONL 事件，支持跨进程查询、健康诊断和短时 TRACE。
- 日志小时轮转、gzip 压缩、保留期和总容量限制已经进入基础设施层。
- Runtime CLI 与 Research CLI 已拆分，研究实现不会反向进入实时运行时。

以下研究线仍保留，但**尚未作为主分支当前能力发布**：Liquidation Research V0、Path Structure Overlap V3、Joint OOS Ledger V2 和 CatBoost Pricing V1。README 不以这些分支上的实验结果描述主分支能力。

## 设计原则

系统围绕六条不可破坏的约束设计：

1. **事实与推断分离**：成交、盘口、OI、清算和路径是事实；特征、概率和方向是派生结果。
2. **实时与研究分离**：Runtime 维护在线状态和生命周期，Research 负责数据集、训练、校准和 OOS 验证。
3. **WebSocket 优先，REST 单一出口**：高频流不通过轮询获取，REST 由共享网关统一调度和保护。
4. **失败关闭**：输入缺失、陈旧、错窗或身份不一致时明确拒绝，不用默认值伪造结果。
5. **身份可追溯**：session、run、window、event、dataset、model、protocol 和 build SHA 用于还原完整链路。
6. **研究不能自动晋升**：模型加载、样本增加或回测改善都不会自动开启 Paper 或 Live。

## 总体架构

系统同时存在两种架构关系：代码依赖关系和实时数据流。两者不能混为一谈。

### 代码依赖

```text
                         trading-core
                    领域事实 / 数学 / 协议
                         ▲          ▲
                         │          │
                   trading-infra    │
              接入 / 存储 / 结算 / Trace
                    ▲          ▲
                    │          │
          trading-runtime    trading-research
          实时状态与服务      数据集 / 训练 / OOS
                    ▲          ▲
                    │          │
              trading_system  trading_research
                 Runtime CLI    Research CLI
```

允许的依赖方向是向 Core/Infra 收敛：

| 组件 | 负责什么 | 不应该负责什么 |
| --- | --- | --- |
| `trading-core` | 领域类型、窗口和方向语义、纯数学、稳定协议、冻结推理原语 | 网络、磁盘、SQLite、终端和进程生命周期 |
| `trading-infra` | 外部接入、共享 REST 网关、结构化存储、归档、锁、Settlement Kernel、Observability | Runtime 或 Research 业务决策 |
| `trading-runtime` | WebSocket 行情、Liquidity、实时特征状态、健康度、重连、监督和展示 | 训练、回测或反向依赖 Research |
| `trading-research` | 数据集构建、训练、校准、bootstrap、时间折 OOS、报告和模型治理 | 修改实时决策或导入 Runtime 实现 |
| 根包 | 两个 CLI 的命令路由和进程入口 | 重新堆积领域实现 |

### 实时数据流

```text
Binance WebSocket ───────────────────────────────┐
  depth / aggTrade / bookTicker / forceOrder    │
                                                 ▼
Binance REST ──► Shared REST Gateway ──► Liquidity Service :8787
  OI / funding / basis / snapshots       │
                                         ├─► 当前盘口与 feed health
                                         ├─► 流动性、成交与微观结构特征
                                         ├─► Wall V2 结构事实
                                         └─► 因果特征带 / 研究输入
                                                        │
                                                        ▼
                                             Research / Future OOS
                                             Path RAW / M2 / M3 / ...
                                                        │
                                                        ▼
                                             Settlement / Dataset / Report

所有进程与阶段 ──► Observability JSONL ──► status / query / doctor
```

实时计算链路遵循：

```text
market.ingest → feature.compute → analysis.evaluate → research.persist
```

每个阶段都应记录输入新鲜度、处理耗时、状态、输出身份和拒绝原因，但不把完整业务载荷复制进诊断日志。

## 市场数据基础设施

### WebSocket 是高频事实源

订单簿增量、逐笔聚合成交、最优价和强平流等高频数据由 WebSocket 持续接收。REST 只承担初始化、低频状态、回补和公开接口查询，避免多个研究程序独立轮询 Binance。

Liquidity 的基础 readiness 由必要行情源决定：

- order book 状态为 `Ready`；
- data confidence 为 `High`；
- 最新快照达到 `execution_grade`；
- depth、aggTrade 和 bookTicker 均存在且未过期；
- 总链路延迟和盘口 age 未超过配置门限。

OI 和 liquidation 是可独立降级的辅助事实。它们暂时没有观测或已经 stale 时，不应把真实的 depth、aggTrade、bookTicker 错判成基础盘口不可用。

### Binance REST 共享网关

本机 `binance-rest-gateway-v2` 是 Binance REST 的唯一共享出口，默认监听 `127.0.0.1:18787`。各模块通过 `caller_id` 声明来源，不直接争抢上游请求额度。

网关负责：

- 只允许白名单市场和路径；
- 校验请求类型与接口权重类别；
- 相同请求合并并按 TTL 复用缓存；
- 统一排队和分钟预算；
- 读取 Binance 返回的 `x-mbx-used-weight-1m`，同时保留本机估算；
- 按调用方统计上游请求、缓存命中、估算权重、429 和 418；
- 收到 429/418 后进入全局冷却，并将冷却状态持久化；
- 限制上游请求超时，防止单个调用长期占住调度器；
- 仅绑定 loopback，不作为公网代理。

`weight_limit_per_minute` 默认配置为 1200，但它是本机保护预算，不代表对所有 Binance 接口、账户或 IP 永久有效的官方上限。运行时应同时观察 `reported_weight_1m`、`effective_weight_1m`、429/418 和 Binance 返回的冷却信息。

查看网关状态：

```bash
curl -sS http://127.0.0.1:18787/v1/health | python3 -m json.tool
curl -sS http://127.0.0.1:18787/v1/status | python3 -m json.tool
```

启动脚本会复用兼容的常驻网关；网关协议不匹配时，只允许在确认端口由受管二进制占用后切换到当前 Release，避免误杀其他本机服务。

### Liquidity Service

Liquidity Service 默认监听 `127.0.0.1:8787`，是实时事实和派生市场状态的统一出口：

```bash
curl -sS http://127.0.0.1:8787/v1/liquidity/health | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v1/liquidity/snapshot | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v2/liquidity/snapshot | python3 -m json.tool
curl -sS http://127.0.0.1:8787/v2/liquidity/events | python3 -m json.tool
```

V1 health/snapshot 描述通用盘口和数据质量；V2 snapshot/events 描述墙、真空区域和证据生命周期。V2 结构事实不可用不等于基础成交或盘口断流。

## Observability 与快速调试

`trading-infra::observability` 是跨进程统一诊断层。每个可执行程序初始化一次，每个长生命周期模块声明 `ModuleDescriptor` 和 `ModuleContext`，并通过同一协议报告生命周期与健康状态。

### 事件协议

结构化事件使用 `observability_event.v1`，固定包含：

- 时间、级别、`event_code`、service、module、layer 和协议版本；
- `session_id`、`run_id`、pid；
- 可选的 symbol、window、event、dataset、model、protocol、build SHA；
- message、latency、输入 age、健康状态、拒绝原因和完整错误链。

模块最少产生 `registered`、`started`、健康状态变化和 `stopped`；计算阶段使用 `compute.started`、`compute.completed` 或 `compute.rejected`。相同错误首次立即记录，随后在 60 秒窗口内聚合。

### 写入与存储策略

- 默认目录：`logs/observability/`；
- 非阻塞有界队列，默认容量 8192；
- DEBUG 默认按 module/event/symbol 每秒最多一次；
- TRACE 仅对显式模块临时开启，最长 15 分钟；
- 按小时轮转，关闭文件经过校验后 gzip 压缩；
- 默认保留 7 天，总量不超过 2GB；
- 活动文件受保护，低磁盘状态会降级；
- DEBUG/TRACE 拥塞时允许丢弃并计数，不阻塞行情线程；
- ERROR 写入失败时回退到 stderr；
- Token、密钥、认证参数和敏感 URL 查询参数在终端和 JSONL 前统一脱敏。

Path RAW 一键入口默认设置 `TRADING_OBSERVABILITY_TERMINAL=0`：Tracing 在后台持续落盘，但不会向业务终端混入 CLI 输出。需要诊断时，在另一个终端查询：

```bash
./target/release/trading_system trace status
./target/release/trading_system trace query --module path-structure-raw --limit 200
./target/release/trading_system trace doctor
```

需要临时观察指定模块的逐事件细节：

```bash
TRADING_TRACE_MODULES=path-structure-raw \
TRADING_TRACE_DURATION_SECS=900 \
TRADING_OBSERVABILITY_TERMINAL=0 \
bash scripts/start_ten_minute_path_structure_live.sh
```

`trace follow` 仍可由操作者手动运行，但不会由 Path RAW 启动器自动拉起：

```bash
./target/release/trading_system trace follow
```

Observability 只用于诊断，不是训练输入，也不是市场或模型事实来源。完整接入契约见 [Observability 运维](docs/observability.md)。

## Settlement 与持久化

Settlement Kernel 位于 Infra，负责固定边界任务的持久化生命周期：

```text
register → arm → due → resolve → deliver → acknowledge
```

默认控制面为 `logs/settlement_control_v1.sqlite3`，使用 SQLite WAL。Kernel 负责：

- 固定结算边界和第一个合格边界后成交；
- 幂等任务、结果投递和 ACK；
- late、retry、quarantine 和 unacked 分类；
- 进程恢复后的继续处理；
- 可查询的结算 trace。

Kernel 不负责下单，也不把迟到证据伪造成输赢。在线运行只执行有索引的小批量维护；物理压缩必须在停机、备份和磁盘空间确认后显式执行。

```bash
./target/release/trading_system settlement-check --config config.yaml
./target/release/trading_system settlement-trace --config config.yaml --id '<id>'
```

详见 [Settlement Kernel 运维](docs/operations/settlement-kernel.md)。

## Path Structure RAW V2

Path RAW 是当前主分支的核心实时研究采集入口。它采集“真实路径事实”，不训练模型、不生成交易信号，也不把未来数据带回 T0。

一键入口会：

1. 生成并传播同一个 `TRADING_SESSION_ID`；
2. 启动或复用本机共享 REST 网关；
3. 启动或复用 Liquidity + Wall V2 最小事实源；
4. 等待盘口达到 `execution-grade`；
5. 启动 Path Structure RAW V2；
6. 在一个 Ctrl-C 下安全关闭入口拥有的子进程；共享的机器级 REST 网关保持常驻。

启动：

```bash
cd /Users/dongqing/trading_system
TRADING_RUNTIME_ROOT="$PWD" \
bash scripts/start_ten_minute_path_structure_live.sh
```

启动前必须存在当前 Release 二进制：

```bash
cargo build --release --bin trading_system
cargo build --release -p trading-infra --bin binance_rest_gateway
cargo build --release -p trading-research --bin ten_minute_path_structure_raw_oos
```

采集器从下一个完整 T0 开始：冻结 T0 结算线，在 `[T0, T0+600s]` 内记录实际成交路径、路径距离和主动成交结构，并在 T0+600 秒后生成标签。启动前的残缺窗口不会补录。

默认输出：

```text
logs/ten_minute_path_structure_raw_future_oos_v2/
logs/ten_minute_path_structure_raw_upstream.log
logs/observability/
```

旧 V1 与修复前协议数据只能用于审计，不能在没有 protocol/build 身份筛选的情况下混入 RAW V2 训练集。是否可训练应由独立窗口数、可训练率、状态覆盖、缺失模式和严格时间折验证共同决定，不能只看累计行数。

## 研究与模型边界

### 十分钟语义

- 方向预测、路径预测、风险预警和激活概率是不同目标，必须分别训练、校准和展示。
- `UP` 表示结算价高于冻结基准价，`DOWN` 表示低于基准价；相等不能强制二分类。
- Path 模型描述窗口内最大上冲、最大下探和路径形态，不等价于最终方向概率。
- 清算压力描述被迫成交及潜在级联，不等价于收益概率。
- M2/M3、Path 和联合模型必须按同一个冻结窗口、as-of 时间和身份协议拼接。
- 模型概率只有通过校准、Future OOS、覆盖率和发布门禁后，才可称为可验证概率。

### 当前主要研究入口

```bash
# Runtime 与运维 CLI
cargo build --release --bin trading_system

# Research CLI
cargo build --release --bin trading_research --features research-cli

# 联合概率 Future OOS
bash scripts/start_ten_minute_joint_probability_live.sh

# 完整研究会话
bash scripts/start_all_research.sh --config config.yaml --bind 127.0.0.1:8787

# BTC 期权公开行情研究
bash scripts/start_btc_options_research.sh

# Polymarket 公开概率采集
bash scripts/start_polymarket_probability.sh --config config.yaml --release
```

`trading_system` 只承载 Runtime/运维命令；研究命令使用 `trading_research`。旧研究命令不会由 Runtime CLI 隐式转发。

## 数据目录与治理

所有相对路径以项目根目录为基准，实际配置以 `config.yaml`、脚本参数和冻结 artifact 为准。

| 路径 | 性质 |
| --- | --- |
| `logs/observability/` | 诊断 JSONL、健康快照和压缩轮转文件；不得用于训练 |
| `logs/current_liquidity_health.json` | Liquidity 当前健康状态 |
| `logs/current_liquidity_snapshot.json` | 最新市场快照 |
| `logs/liquidity_wall_v2/` | Wall V2 拓扑和证据生命周期 |
| `logs/ten_minute_path_structure_raw_future_oos_v2/` | 独立十分钟路径事实和结算标签 |
| `logs/settlement_control_v1.sqlite3` | Settlement Kernel 控制面 |
| `logs/ten_minute_*` | 各十分钟研究管道的状态、预测和结算输出 |
| `artifacts/research_runs/` | 不可变训练、校准、模型和审计产物 |
| `artifacts/research_archives/` | 研究归档，不是临时构建缓存 |
| `target/` | 可重建的 Rust 构建产物 |

磁盘治理原则：

- 优先清理可重建的 `target/debug` 和 incremental 产物；
- 不手工删除运行中的 SQLite WAL/SHM；
- 不删除未确认、待结算、重试或隔离记录；
- 唯一研究数据先校验、压缩和归档，再考虑删除源文件；
- 训练时按 schema、protocol、collector build、时间范围和数据质量显式筛选。

## 新模块接入要求

新增行情源、计算器、分析器或研究任务时，至少完成：

- 将稳定领域类型放入 Core，共享外部能力放入 Infra；
- 高频行情优先使用 WebSocket，Binance REST 走共享网关并提供唯一 `caller_id`；
- 声明 `ModuleDescriptor`，携带 `ModuleContext`；
- 产生 registered、started、healthy/degraded/unavailable/recovered、stopped；
- 计算任务产生 started、completed/rejected、latency 和 rejection reason；
- 数据记录包含 schema/protocol/build 身份，不能只依赖文件名或旧 `config_hash`；
- 热路径不直接执行日志文件 I/O；
- 不在非显示模块新增 `println!` / `eprintln!`；
- 为断流、陈旧输入、拒绝、恢复、退出 flush 和协议兼容增加测试。

当前系统已为模型迭代提供数据与诊断基础，但**模型热加载、版本路由、影子发布、自动回滚和训练数据注册表尚未作为统一基础设施完成**。在这些能力进入主分支前，不能把“无需停进程更新模型”描述为现成功能。

## 验证

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
cargo test --workspace --all-targets --all-features
```

启动器修改后至少执行对应 shell 语法测试和脚本测试。测试通过不能替代实时 health、数据新鲜度、Future OOS 落盘和 Settlement 证据检查。

## 文档

- [v0.4.0-research 发布说明](docs/releases/v0.4.0-research.md)
- [Observability 运维](docs/observability.md)
- [Settlement Kernel 运维](docs/operations/settlement-kernel.md)
- [十分钟联合概率 OOS](docs/operations/ten-minute-joint-probability-oos.md)
- [十分钟 M0 概率](docs/operations/ten-minute-m0-probability.md)
- [分层重构基线与进度](docs/refactor/2026-08-17-baseline-and-progress.md)
- [基础设施统一报告](docs/refactor/2026-08-18-infrastructure-consolidation-report.md)
- [历史设计与研究归档](docs/archive/2026-09-15/README.md)

历史实验、已完成计划和旧修复报告已经进入带校验信息的日期归档。阅读旧文档时以其中的时间和协议版本为准，不要把历史设计当作当前运行语义。
