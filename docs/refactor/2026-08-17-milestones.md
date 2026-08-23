# 交易系统分层重构里程碑看板

更新时间：2026-08-23

这份看板把大量可回滚的小提交重新归并为可验收的阶段。单个 commit 不是里程碑；只有
阶段目标、验收证据和回滚点同时具备，阶段才算完成。

## 总体硬指标

| 指标 | 恢复基线 | 当前 | 最终门槛 | 状态 |
| --- | ---: | ---: | ---: | --- |
| 非测试生产 Rust 行数 | 120,894 | 114,836 | ≤90,350 | 未达成 |
| 超过 800 行的生产文件 | 43 | 20 | 持续下降，最终逐项审计 | 进行中 |
| Runtime 不依赖 Research | 否 | 是 | 必须保持 | 已通过架构测试 |
| Core 不依赖上层 crate | 否 | 是 | 必须保持 | 已通过架构测试 |
| 模型/CSV/JSON/SQLite 协议 | 基线 | 未变 | 必须兼容 | 已通过回归 |

当前相对基线减少 6,058 行（约 5.0%），距离 90,350 行还差约 24,486 行。因此项目仍处于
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

### M7 — 发布验证与恢复运行（未开始）

- 两个 release 二进制构建、依赖/体积报告、只读配置验证。
- Liquidity、Polymarket、策略 dry-run、Crowd Entry、M2、M4、Path Risk 研究记录器连续运行
  2 小时，覆盖至少 12 个完整十分钟窗口。
- 无 schema 轮转异常、结算积压、恢复错误、重复事件和概率输出差异后，才恢复长期样本积累。
- 不自动启用正式交易。

## 当前回滚点

- 最近已验证提交：`35439fb refactor: unify shared oos json persistence`
- 上一批回滚点：`39f371d refactor: retire legacy crowd entry settlement path`
- 工作树：`/Users/dongqing/trading_system/.worktrees/project-structure-refactor`
- 分支：`codex/project-structure-refactor`

下一次代码变更必须先在 M6 范围内形成一整批可量化减码，再提交；期间不再把单纯拆文件或
只增加所有权胶水代码描述成“里程碑完成”。
