# 交易系统分层重构里程碑看板

更新时间：2026-08-23

这份看板把大量可回滚的小提交重新归并为可验收的阶段。单个 commit 不是里程碑；只有
阶段目标、验收证据和回滚点同时具备，阶段才算完成。

## 总体硬指标

| 指标 | 恢复基线 | 当前 | 最终门槛 | 状态 |
| --- | ---: | ---: | ---: | --- |
| 非测试生产 Rust 行数 | 120,894 | 110,085 | ≤90,350 | 未达成 |
| 超过 800 行的生产文件 | 43 | 0 | 0 | 已达成 |
| Runtime 不依赖 Research | 否 | 是 | 必须保持 | 已通过架构测试 |
| Core 不依赖上层 crate | 否 | 是 | 必须保持 | 已通过架构测试 |
| 模型/CSV/JSON/SQLite 协议 | 基线 | 未变 | 必须兼容 | 已通过回归 |

当前相对基线减少 10,809 行（约 8.9%），距离 90,350 行还差约 19,735 行。因此项目仍处于
“架构边界已建立、生产面继续瘦身”的中段，不能标记为重构完成。

## 里程碑状态

### M0 — 停机、冻结与恢复点（已完成）

- 恢复标签：`pre-refactor-20260817`
- 已完成进程停机、8787 端口检查、SQLite 备份、`quick_check`、WAL checkpoint 和保留策略审计。
- 唯一数据库备份与研究资产保留策略记录在
  `docs/refactor/2026-08-17-baseline-and-progress.md`。

### M1 — 分层工作区骨架（已完成）

- 已建立 `trading-core`、`trading-infra`、`trading-runtime`、`trading-research` 四个物理 crate。
- `trading-runtime` 不依赖 `trading-research`；`trading-core` 不依赖上层 crate。
- `cargo check --workspace --all-targets` 与架构边界测试通过。

### M2 — Settlement Kernel 单一所有权（已完成）

- 生产结算路径已固定由 Kernel 负责；Legacy/Shadow 执行分支已退出生产编译面。
- 任务草稿、证据校验、协议解码、CSV 交付幂等性和 adapter metadata 已有共享所有者。
- 历史兼容逻辑保留为测试/读取器，不删除有效审计断言。

### M3 — Runtime / Research CLI 分离（已完成）

- `trading_research` 承载研究命令；`trading_system` 保留实时命令和一版本兼容转发。
- 默认 Runtime 构建不拉入 Research 实现；启动脚本和退出码回归通过。

### M4 — 共享基础设施与 OOS 生命周期（已完成基础版，仍有残余重复）

- 原子文件、JSON、Managed CSV、进程锁、OOS identity、概率指标和 OOS 状态/报告骨架已有共享实现。
- 最新提交 `35439fb` 将 OOS durable/buffered JSON 写入收敛为一个策略实现。
- 尚未完成的部分是 Runtime/App/Research 中剩余的状态生命周期、CSV ledger 和显示骨架重复。

### M5 — 研究模块物理迁移（已完成边界，待继续瘦身）

- M0/M2/M3/M4、Path Risk、Crowd Entry Joint Path、Microstructure 等研究实现已迁入
  `trading-research`；共享推理/协议进入 Core，I/O 进入 Infra。
- 当前架构测试和固定输入黄金测试证明模型数学、序列化字段和输出路径未改变。

### M6 — Runtime 生产面减码（进行中，下一正式里程碑）

验收不再以“拆了几个文件”为准，而是必须同时满足：

1. 选定至少两组跨 App/Liquidity/Research 的重复持久化、状态生命周期或指标实现，并删除
   重复生产代码，而不是只移动文件。
2. Runtime 生产源码相对当前 47,270 行有可复核的净减少；本阶段目标至少减少 2,000 行，
   并使超大生产文件至少再减少 5 个。
3. 固定输入下 M2/M3/M4、Path Risk、Crowd Entry 输出逐字节/数值保持一致；CSV/JSON/SQLite
   schema、CLI 文案和启动参数保持兼容。
4. 架构测试先锁定所有权边界，聚焦测试和全量 workspace 回归全部通过后，才创建 M6 里程碑提交。

#### M6-A — 五个大文件职责收敛（已完成）

本阶段不是按单个 commit 验收。以下五个生产文件必须在同一里程碑内全部降至 800 行以内：

| 文件 | M6-A 起点 | 当前 | 状态 | 目标职责边界 |
| --- | ---: | ---: | --- | --- |
| `trading-research/src/microstructure_edge.rs` | 1,384 | 701 | 已达门禁 | 指标计算、窗口生命周期、输入解析、报告展示分离 |
| `trading-infra/src/settlement/store.rs` | 1,281 | 490 | 已达门禁 | schema、任务查询、结果交付、维护查询与行映射分离 |
| `trading-runtime/src/app/polymarket_context.rs` | 1,246 | 725 | 已达门禁 | 采集生命周期、方向合约选择、特征构建、终端展示分离 |
| `trading-infra/src/depth_compact_archive.rs` | 1,225 | 663 | 已达门禁 | 聚合状态、分区发布、校验读取、保留恢复分离 |
| `trading-runtime/src/liquidity_display.rs` | 1,223 | 370 | 已达门禁 | 总览、盘口、成交/爆仓、结构位展示分离 |

M6-A 硬门禁：

1. 上述五个文件全部 `<=800` 生产行，超大文件总数至少从 20 降至 15。
2. 拆出的模块必须有单一职责；禁止用宏、压缩格式或删除说明来降低行数。
3. 记录整个阶段生产总行数变化；发现语义等价的重复实现时必须共享并删除，但不为减码强造抽象。
4. 动态配置、模型数学、CSV/JSON/SQLite schema、CLI 文案和固定输入输出保持不变。
5. 五个目标全部完成并通过 workspace 全量回归后，才标记 M6-A 完成并创建里程碑提交。

验收结果：超大生产文件由 20 个降至 15 个，M6-A 相对起点净减少 106 行生产代码；
`cargo fmt --check`、workspace 全目标编译和完整测试回归通过。结构调整未改变动态配置、
模型数学、持久化 schema 或 CLI 文案。

#### M6-B — 编排与显示大文件职责收敛（已完成）

- `command_cli.rs` 将研究子命令协议迁入 566 行的独立所有者，顶层降至 441 行。
- `app/display.rs` 将市场上下文和扫描原因渲染分离，顶层降至 594 行。
- `liquidity_monitor.rs` 将成交量画像计算迁入 399 行模块。
- `polymarket_probability.rs` 将采集生命周期迁入 469 行模块，顶层降至 426 行。
- `ten_minute_m2/future_oos.rs` 将报告与发布门禁迁入 220 行模块，顶层降至 690 行。

验收结果：超大生产文件由 15 个降至 10 个；明确模块接口增加 23 行生产代码。聚焦测试、
架构门禁和 workspace 回归用于确认 CLI 参数、显示文案、概率采集及 OOS 指标保持兼容。

#### M6-C — 研究状态与报告职责收敛（已完成）

- `poly_two_leg_report.rs` 分离历史源读取和统计/bootstrap 计算，三个生产模块均低于 800 行。
- `ten_minute_candidates/state.rs` 分离窗口状态转移与原子持久化，动态治理配置和协议字段保持原样。

验收结果：超大生产文件由 10 个降至 8 个；模块边界增加 31 行生产代码。Poly Two-leg 报告
回归、候选状态机回归和架构门禁用于锁定解析、指标、状态迁移及持久化行为。

#### M6-D — 运行时概率控制器职责收敛（已完成）

- Crowd Entry 概率运行时分离传统生命周期、双影子采样和联合路径控制器。
- 跨市场概率采集器分离采集生命周期与历史恢复、报价映射和结算辅助逻辑。

验收结果：超大生产文件由 8 个降至 6 个；模块边界增加 18 行生产代码。专项回归用于锁定
Monte Carlo 生命周期、联合路径冻结、跨市场报价构建、结算幂等和终端文案。

#### M6-E — 十分钟定价研究职责收敛（已完成）

- `ten_minute_pricing.rs` 分离 markout 历史读取与统计、bootstrap、阶段诊断计算。
- 保持报告协议、动态报告配置、概率指标、随机种子和终端格式不变。

验收结果：超大生产文件由 6 个降至 5 个；模块边界增加 12 行生产代码。18 个定价专项测试、
全目标编译和架构门禁用于锁定加载、结算、概率质量、事件收益及阶段诊断行为。

#### M6-F — Path Risk 训练职责收敛（已完成）

- `training.rs` 分离训练编排与分位数、触达、首侧拟合和评估实现。
- `structural_sweep.rs` 分离候选 artifact 持久化与严格因果特征变换。
- 保持 pinball loss、时间折、L2 网格、特征配方、seed 和候选门禁不变。

验收结果：超大生产文件由 5 个降至 3 个；模块边界增加 33 行生产代码。Path Risk 训练与
结构扫描专项回归、全目标编译和架构门禁用于锁定模型数值及不可变 artifact 行为。

#### M6-G — 跨市场概率职责收敛（已完成）

- 跨市场 Alpha 分离最终决策、融合关系、市场共识与历史公平概率估计。
- 保持去重、时间因果、收缩、报价权重、价值门禁和输出结构不变。

验收结果：超大生产文件由 3 个降至 2 个；模块边界增加 25 行生产代码。21 个跨市场概率
专项测试、全目标编译和架构门禁用于锁定概率、决策与研究指导行为。

#### M6-H — M0 与 Lead5m 模型职责收敛（已完成）

- M0 Probability 分离数据集、拟合与候选特征冻结，顶层保留训练选择和公共协议。
- Lead5m 分离数据集不可变发布与训练、基准比较、质量门禁。
- 保持时间切分、OOF 校准、sealed OOS、特征顺序、协议哈希和 artifact schema 不变。

验收结果：超过 800 行的生产文件由 2 个降至 0 个；模块边界增加 27 行生产代码。M0 训练、
数据集、推理、Lead5m 训练和 Future OOS 回归用于锁定概率数值与因果边界。

#### M6-I — 重复基础设施净减码（进行中）

- 第一批将七个 Runtime CSV 采集器的可选浮点与整数 wire formatter 收敛到 Infra。
- 每个历史 schema 的小数精度和非有限值策略保持不变，并由共享单元测试及采集器回归锁定。
- 当前仅净减少 3 行生产代码，不单独视为正式减码里程碑；下一批继续处理更大的 OOS 生命周期重复。

#### M6-J — M4 历史研究生产链退休（已完成）

- 保留 Dual-head 冻结模型推理、Future OOS、历史 artifact 和全部运行数据。
- 退休普通统一 M4、Recovery、Recovered/Dual-head 重新训练、Phase Structure 及其 CLI。
- 相对 `45f1c33` 净减少 4,817 行生产 Rust，达到整批减码门槛。
- 退休清单与恢复点见 `docs/refactor/retired/2026-08-23-m4-historical-research.md`。

#### M6-K — Crowd Entry Dual Shadow 比较执行链退休（已完成）

- 保留 V5 Monte Carlo 与 V6 Joint Path 的独立预测、记录和结算，不修改两者模型数学。
- 退休配对机会状态机、比较控制器、专属写入器、Kernel 任务适配和四个失效配置项。
- 历史状态、evaluation、freeze、comparison、settlement payload/result 集中由只读 archive
  模块负责，旧 YAML 字段保持可读取，历史运行数据不删除。
- 从上一测量点 110,085 行降至 108,460 行生产 Rust，净减少 1,625 行；相对重构基线
  累计减少 12,434 行，超大生产文件保持为 0。
- 退休清单与恢复点见
  `docs/refactor/retired/2026-08-24-crowd-entry-dual-shadow-runtime.md`。

### M7 — 发布验证与恢复运行（未开始）

- 两个 release 二进制构建、依赖/体积报告、只读配置验证。
- Liquidity、Polymarket、策略 dry-run、Crowd Entry、M2、M4、Path Risk 研究记录器连续运行
  2 小时，覆盖至少 12 个完整十分钟窗口。
- 无 schema 轮转异常、结算积压、恢复错误、重复事件和概率输出差异后，才恢复长期样本积累。
- 不自动启用正式交易。

## 当前回滚点

- 最近已验证提交：`874a93c refactor: split m0 probability model modules`
- 上一批回滚点：`7b70e72 refactor: split cross market probability model`
- 工作树：`/Users/dongqing/trading_system/.worktrees/project-structure-refactor`
- 分支：`codex/project-structure-refactor`

下一次代码变更必须先在 M6 范围内形成一整批可量化减码，再提交；期间不再把单纯拆文件或
只增加所有权胶水代码描述成“里程碑完成”。
