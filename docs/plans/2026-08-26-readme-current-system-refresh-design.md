# README 当前系统全面重写设计

## 目标

将根目录 README 重写为当前交易系统的可信入口，使使用者无需阅读历史重构记录即可理解安全边界、Workspace 分层、双 CLI、主要实时与研究管道、数据资产和验证方式。

本次仅更新文档，不改变模型数学、配置、命令行为、输出路径、Schema、运行状态或发布门禁。

## 读者与信息顺序

README 同时面向日常运行者和后续开发者，采用由安全到操作、再到内部结构的顺序：

1. 系统定位与 Research/Paper/Live 边界。
2. 五层 Cargo Workspace 与依赖方向。
3. Runtime 和 Research 两个二进制的职责与构建方式。
4. 常用启动入口和各管道的独立启动方式。
5. 管道、数据、结算、健康与故障排查。
6. 开发验证命令与深层文档索引。

历史实验、候选推导和重构过程继续保存在 `docs/plans/`、`docs/research/` 与 `docs/refactor/`，README 不复述已经退休的实现。

## 架构表达

README 使用当前物理边界：

- `trading-core`：纯领域事实、窗口、概率原语、协议与冻结推理。
- `trading-infra`：交易所接入、存储、归档、锁和 Settlement Kernel。
- `trading-runtime`：实时状态、Liquidity、App、Crowd Entry、显示和生命周期。
- `trading-research`：数据集、训练、校准、OOS、回测、治理和报告。
- 根包 `trading_system`：实时 CLI 与一个版本的研究命令兼容转发。
- 根包 `trading_research`：受 `research-cli` feature 控制的研究 CLI。

文档明确禁止 Runtime 反向依赖 Research，并将共享纯逻辑和共享 I/O 分别归入 Core 与 Infra。

## 启动与命令策略

快速启动覆盖：

- 完整研究会话。
- Runtime/Liquidity/Alpha。
- 十分钟 M2/M3 实时看板。
- M4 Future OOS。
- Path Risk V2 Live OOS。
- Crowd Entry 十分钟概率。
- Polymarket 公开概率采集。

每条命令必须与当前脚本帮助、Cargo feature 和实际二进制所有权一致。研究命令优先展示 `trading_research`；实时和结算运维命令使用 `trading_system`。兼容转发只作为迁移说明，不作为推荐入口。

## 数据与安全边界

保留当前有效的输出路径、固定边界结算语义、盘口 readiness、单实例锁、幂等持久化、迟到证据和离线 SQLite 维护说明。删除或改写 Legacy/Shadow 仍可执行、旧物理模块路径以及单一大 crate 等过时描述。

README 必须持续强调：

- 默认 `dry_run: true`。
- Research-only 管道不会自动晋升 Paper 或 Live。
- Settlement Kernel 负责结算证据与投递，不负责下单。
- 概率输出是否可用由校准、Future OOS 和发布门禁决定。
- 未跟踪样本、模型和历史产物不是构建缓存，不能随文档整理删除。

## 验证

重写后执行：

- README 中脚本和文档链接存在性检查。
- 所有展示命令与对应 `--help`/脚本 usage 对照。
- 架构名称与 Cargo manifests 对照。
- `cargo fmt --check`。
- `cargo check --workspace --all-targets`。
- `cargo test --workspace --all-targets`。
- `cargo test --workspace --all-targets --all-features`，覆盖 Research CLI 套件。

本次不启动长期服务，不修改实时数据，不执行正式交易。
