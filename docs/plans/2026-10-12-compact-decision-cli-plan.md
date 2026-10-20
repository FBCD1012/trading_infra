# Compact Decision CLI Implementation Plan

**Goal:** 将成交＋连续半径 OOS CLI 改成四行、决策优先且不泄漏低置信度方向的原位刷新面板。

**Architecture:** 只改研究 OOS 的展示投影和启动器默认输出目录。模型推理、样本采集、报告落盘与门槛逻辑保持不变；四行面板继续复用 `PanelRenderer`。

**Tech Stack:** Rust、serde_json、Python unittest、Cargo。

### Task 1: 锁定四行展示合同

**Files:**
- Modify: `crates/trading-research/src/continuous_trade_gate/live/cli.rs`

1. 先把单元测试改为四行合同：结论、依据、上次、样本。
2. 增加低于 56% 不泄漏方向、输入受限和停止终帧测试。
3. 运行定向测试并确认旧实现失败。

### Task 2: 实现四行投影

**Files:**
- Modify: `crates/trading-research/src/continuous_trade_gate/live/cli.rs`

1. 增加结算时钟、剩余时间和方向标签小函数。
2. 将 `lines` 改为四行并使用客观模型字段生成依据。
3. 保持非 TTY 事件发布节流和终帧清屏语义。
4. 运行 Rust 定向测试。

### Task 3: 处理 OOS 身份目录

**Files:**
- Modify: `scripts/lib/continuous_state_launcher.py`
- Modify: `scripts/tests/test_continuous_state_launcher.py`

1. 先把启动器测试期望改为 `continuous_state_future_oos_v3` 并确认失败。
2. 更新默认目录，保留用户显式覆盖能力。
3. 运行 Python 启动器测试。

### Task 4: 构建与验证

1. 运行相关 Rust/Python 测试。
2. 构建 release `continuous_state_filtered_oos`。
3. 检查 diff，确认未改模型与采集逻辑。
4. 不自动停止当前采集；交付下次安全重启命令。
