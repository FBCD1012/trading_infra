# Observable-depth enhancement implementation plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Implement approved option 2: train a separately versioned enhancement using the depth actually observable from retained Raw Tape, anchored to the matching frozen M2/M3 + Path joint. Never represent partial 200 bps as complete.

**Architecture:** Reuse OrderBook, its immutable snapshot coverage certificate, closed Tape readers, causal phase capture, TradeReplay, the frozen direction/path inference, probability-space trees and learned dynamic gate. Add a shared pure observable-depth projection (10/20/100/200 bps), with per-side completeness and reconstruction/freshness evidence. Invalid phases fall back exactly to the frozen joint. This is historical receipt-time reconstruction, not proof of historical online publication and not Future OOS.

**Tech Stack:** Rust, existing serde/anyhow/chrono, existing durable research artifacts and SHA-256 manifests. No collector restart, live model promotion, sample deletion, source refetch, or changes to transport/admission/trading logic.

## Task 1 — Versioned causal feature contract

- Files: `crates/trading-core/src/range_depth.rs`, `crates/trading-core/tests/range_depth.rs`, new research observable-depth module/tests, `wall_candidate_replay.rs`.
- RED: prove a certified 10 bps range can coexist with incomplete 20/100/200 bps; sparse outer levels cannot expand completeness; missing, stale, future and cross-recovery phases reject; masks distinguish partial from complete; feature ordering is stable.
- GREEN: share the existing sorted-book accumulation and add a separate observable-depth schema. Capture it on the same replay cuts, without weakening the old full-depth contract.
- Verification: focused core/replay/observable tests, old live-range tests unchanged.

## Task 2 — Matching-base, all-retained-data reconstruction

- Files: `v3_joint_dataset.rs`, new observable dataset builder/bin/tests.
- Extract inference over one explicit frozen joint model and its actual M2/M3/Path dependencies; preserve the old FrozenJoint wrapper and golden results. Do not fabricate the old three-variant bundle.
- Bind fold_06 `bases.json` and `joint.json` by hashes, cutoff and feature identity. Reconstruct retained closed aggTrade and depth archives; preserve every attempted window/rejection and report daily counts, flats, quality coverage and source hashes.
- Same fixed target: T0+600s, feature cutoff T0+180s and decision receipt deadline T0+182s. Group all phases by window. No future reference depth/error enters features. All archived sources are read-only; incomplete outputs never receive COMPLETE status.
- Verification: deterministic base equivalence, missing-input rejection/fallback and source identity tests; actual bounded replay of the retained dates.

## Task 3 — Chronological exploratory training and report

- New separately versioned Rust trainer, frozen feature names and dependencies.
- Predeclare expert fit / gate fit / untouched chronological holdout by UTC days before viewing performance. Fixed small tree complexity; no holdout selection, no forced positive enhancement weight, no fixed 50% weighting. Skip training with an explicit insufficient-data result if stages are too small.
- Report same-window base vs dynamic enhancement Log Loss/AUC/Brier/ECE, per-day and paired differences, eligible/fallback counts, direction corrections/harms, sample and independent day counts. Flat outcomes reported separately, not silently recoded. No profitability or live-OOS claim.
- Save immutable new model/report/source manifests; verify exact fallback and held-out timing.

## Task 4 — Prospective integration, separate review checkpoint

- Reuse the same pure feature projection at the live boundary. Supply truthful recovery/receipt clocks and bind the new matching base identity. Until those clocks are available, no invented reconstruction age and no promotion.
- Add prediction-only adapter tests; deployment/restart remains a separate explicit user decision after evidence review.

## Acceptance and boundaries

- New schema and weights never overwrite the old complete-range model.
- Partial range is an observable feature, not a certified total or lifecycle absorption claim.
- Missing/discontinuous/stale/future data return the original joint probability bit-for-bit.
- Split and model selection use only earlier dates; decision-time inputs exclude labels and later trades.
- Results remain RESEARCH ONLY / NO TRADE; a small historical holdout cannot justify live trading.

## Workspace decision

Continue on existing feature branch `codex/wall-evidence-continuity`: the approved design depends on extensive uncommitted replay and model work here. Existing attached worktrees lack those dependencies. Preserve all unrelated changes; do not commit, merge or deploy as part of this request.

## Predeclared first experiment (before model metrics)

- Frozen anchor: `three_month_current_joint_20261002_v1/fold_06/{bases,joint}.json` (actual matching M2/M3/Path and interactive fusion; hashes persisted).
- UTC dates: expert fit 2026-09-28 through 2026-10-01; independent gate fit 2026-10-02; held-out evaluation 2026-10-03 through 2026-10-04. Purge rows whose label/grace period reaches the next stage. No automatic refit/selection on held-out labels.
- Expert: existing probability-space boosted trees, depth 2, 40 rounds, minimum leaf 30. Gate: existing learned conditional mixture, depth 1, minimum leaf 20, L2 0.01. No additional calibrator on these small stages.
- Minimum eligible non-flat samples: expert 80, gate 40, holdout 40. Below these counts record insufficient evidence; do not lower thresholds after seeing outcomes.
- Features: preserved joint context (18) + M3/M2/difference trade features (81) + three-phase observable depth and quality (63). Quality is receipt-causal, not estimated against future/reference depth.
- This cohort has already been explored for source quality and other models. Held-out here means untouched by this fit, not a pristine research-history holdout or Future OOS.
- Clock clarification from review: retain the existing trade reconstruction's phase+2s receipt grace. Features stop at T0+180s; inference is possible by T0+182s, not necessarily at exactly 180s. Depth uses the stricter 0/120/180s receipt cut. Scoring timestamps and protocol explicitly record 182s; the target remains T0+600s.

## 2026-10-05 实施与结果报告

### 本轮结论

方案 2 的研究链路已实现，并实际训练、冻结了独立版本。**没有证明增强优于原联合，不批准实时替换。** 本轮解决的是“可观测、部分盘口有明确训练口径”，不是把 200 bps 修成完整数据，更不是宣布原来的参考误差长尾消失。

复用原 OrderBook、Raw Tape 归档读取、因果回放、M2/M3＋Path 推理及概率空间树模型。新增 10/20/100/200 bps 的逐侧完整性标记、重建年龄与新鲜度特征。旧完整范围模型及其门禁未放宽。底座保持 fold_06 的实际配套模型，不是线上其他版本的拼接。

成果目录：`artifacts/research/observable_depth_enhancement_20261005_v1/`。

- `protocol.json`：预先固定的特征顺序、切分日期、参数和二进制 SHA。
- `sources.json`、`phase_ledger.json`：原始归档身份、逐窗口联合输入及三阶段盘口证据。
- `dataset.json`、`rejections.json`：全部保留的样本及基础输入拒绝，不删除源数据。
- `model.json`、`predictions.json`、`evaluation.json`：新模型、逐条留出预测及评分。
- `report.json`：文件哈希、覆盖、逐日数量与拒绝原因。

### 数据规模（日期为 UTC）

实际读取保留的闭合归档；七天共检查 1,008 个固定十分钟窗口。501 个可重建匹配底座，456 个具备三阶段可观测盘口。没有将 30 秒参考快照或同一窗口的三次取样重复计作独立样本。全部 501 个窗口中平价数为 0。

来源校验共 266 个分区（成交 133、深度 133），11,972,107 条归档记录。二进制 SHA-256：`ce28c161bcbfa07ef05e842547f200f83f1bdbf72f1afe87c79fa1fd7f685f4e`。校验数量不是独立样本量。

| 日期 | 检查窗口 | 底座可用 | 盘口增强可用 | 平价 |
|---|---:|---:|---:|---:|
| 09-28 | 144 | 71 | 54 | 0 |
| 09-29 | 144 | 54 | 50 | 0 |
| 09-30 | 144 | 65 | 63 | 0 |
| 10-01 | 144 | 107 | 101 | 0 |
| 10-02 | 144 | 83 | 73 | 0 |
| 10-03 | 144 | 39 | 39 | 0 |
| 10-04 | 144 | 82 | 76 | 0 |

| 阶段 | 底座窗口 | 增强合格非平价窗口 | 平价 |
|---|---:|---:|---:|
| 增强专家训练 09-28—10-01 | 296 | 268 | 0 |
| 独立权重训练 10-02 | 83 | 73 | 0 |
| 留出评分 10-03—10-04 | 121 | 115 | 0 |
| 阶段边界隔离 | 1 | 0 | 0 |

507 个基础窗口拒绝：Raw Tape 不连续 303、成交陈旧 98、M0 分钟收盘陈旧 75、迟到秒输入 27、成交当时不可用 4。底座可用但盘口增强不可用的 45 个：深度陈旧/未来时钟 44、三阶段重建连续性不一致 1。拒绝不是把数据删除，也不是 507 次独立网络故障。

### 覆盖质量

以下 1,368 个阶段点来自 456 个增强合格窗口，不能当作 1,368 个独立标签。

| 范围 | 双侧完整阶段点 | 三阶段均双侧完整的窗口 |
|---|---:|---:|
| 10 bps | 272/1368 | 55/456 |
| 20 bps | 0/1368 | 0/456 |
| 100 bps | 0/1368 | 0/456 |
| 200 bps | 0/1368 | 0/456 |

因此连 10 bps 也不能每次默认完整；新版为每侧、每阶段单独带完整性标记，外侧数值明确只是观测金额。盘口事件年龄 P50 96 ms、P95 388 ms、最大 1,926 ms。快照重建年龄 P50 4,618.91 秒、P95 15,425.821 秒；后者是距重建起点多久，**不是当前行情延迟**。

### 留出结果

同一批 121 个留出窗口，包含 6 个盘口不可用时的精确原联合回退：

| 模型 | Log Loss ↓ | AUC ↑ | Brier ↓ | ECE ↓ |
|---|---:|---:|---:|---:|
| 匹配原联合 | 0.546794 | 0.843733 | 0.183119 | 0.119375 |
| 可观测盘口动态增强 | 0.562920 | 0.819650 | 0.190386 | 0.109915 |

只比较 115 个盘口合格窗口：原联合 LL 0.552593 / AUC 0.833535 / Brier 0.185517；增强 LL 0.569560 / AUC 0.807809 / Brier 0.193164。ECE 小幅改善不能抵消其他指标的恶化，也不足以证明校准稳定。

逐日 LL：10-03 为 0.585303 → 0.603564（39 个窗口），10-04 为 0.528479 → 0.543589（82 个窗口）。没有用这两天重调树深、阈值或权重。

实际权重由独立训练段学习：条件树按 `t0_log_depth_age_ms ≤ log(128)` 切分，左叶 50 个权重训练样本学得权重 0，右叶 23 个学得权重 1。这不是人为固定 50%，但它依赖约 127 ms 的采集时效分界，**不能解释为已发现稳定的市场意图**。留出中 16 个窗口概率改变，修正方向 0 个、新增误判 2 个；余下 99 个盘口合格窗口学得零权重，另有 6 个缺失回退。

只有两天留出日期，窗口之间仍有时间相关性；不把指标库的 `independent_events=121` 误读为 121 个统计独立市场状态。此前研究也探索过这个历史时期，本轮是该候选的时间留出，不是未被研究触碰过的 Future OOS。

### 冻结身份与上线边界

- 匹配底座身份：`b24aee0fbf98fcc48d72355222b23bfe939c235e71c7befeef358ab0d06fa2b7`。
- 新模型 SHA-256：`ef766d06e261ab04e854d8320659b5672ca7e83e6657614e62faaf48add5a644`。
- 模型推理强制校验底座身份、训练截止时间、特征顺序与树结构；缺失盘口精确回退，不填零。
- 保留原始基座文件字节，避免复制时改变哈希。M2/M3 角色、共同协议、训练时钟都做校验。
- 没有重启采集、切换线上模型、删样本或改 REST/行情门禁。Task 4 的实时发布和独立 Future OOS **尚未执行**：本轮候选不值得直接替换。
- 后续研究应先检查采集时效条件的泛化，以及完整近价证据的增量作用；不能根据本轮留出坏例事后选出“最好”版本，再把同一批留出重新称作未见测试。

### 审查与验证

独立只读审查发现并修复两项 P2：推理未核验基座/截止时间，以及 M2/M3 依赖角色未核验。对应失败测试已复现，再通过修复后的回归；复核无剩余 P1/P2。共享输入和回放回归、真实冻结产物重算、工作区编译结果按本轮实际命令记录，不宣称完整工作区测试全部通过。

- `cargo test -p trading-core --test range_depth`：5/5。
- 研究专项 `observable_depth`、`observable_depth_training`、`v3_joint`、`wall_candidate_replay`、`range_depth_parity`、`live_range_depth`：64/64。
- `cargo test -p trading-research --test observable_depth_artifact -- --ignored`：1/1；验证全部产物哈希、复制后底座身份、501 个原联合结果、456 个盘口向量和121个留出预测重算。缺失回退比对位模式；其余浮点重算容差 1e-12。
- `cargo build --release -p trading-research --bin observable_depth_research`、`cargo check --workspace --all-targets`：通过。
- 定向 rustfmt 检查与 `git diff --check`：通过。
- 扩大执行 `cargo test -p trading_system --test architecture_boundaries`：166/168；两项未通过：旧 `historical_dynamic_enhancement.rs` 入口没有统一观测初始化，仓库直接终端输出计数 382 超出原迁移基线。本轮新增入口已初始化统一观测，新模块没有增加 `println!`/`eprintln!`；未趁此次任务修改其他历史入口或放宽架构基线。
- **未运行 `cargo test --workspace`，未声明全工作区测试全绿。**

重现实验（需选择新的、尚不存在的输出目录；不会启动行情或切换模型）：

```sh
RUST_LOG=info TRADING_RUNTIME_ROOT="$PWD" \
target/release/observable_depth_research \
  --tape artifacts/market_tape_v1 \
  --base-dir artifacts/research/three_month_current_joint_20261002_v1/fold_06 \
  --output artifacts/research/observable_depth_enhancement_20261005_replay2 \
  --start 2026-09-28 --end 2026-10-05 \
  --gate-start 2026-10-02 --test-start 2026-10-03
```

归档有保留期，后续重跑必须以本轮 `sources.json` 核对来源是否仍在、是否完全相同；日期相同不保证来源相同。第一次运行继承 `RUST_LOG=warn`，所以只有生命周期日志显示在终端；并非归档回放卡住。
