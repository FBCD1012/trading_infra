# 单一联合方向 CLI 设计与实施计划

**Goal:** 只向操作员展示一个冻结的联合方向预测，不展示 M2/M3 中间概率。

**Architecture:** research 显示模块只投影已有 Prediction/Settlement；不改模型、因果时钟、账本或 build 身份。预测卡片一次输出；交互终端每秒覆盖一行倒计时，文件输出只记录状态变化与预测/结算事件。Trace 留后台。

**Tech Stack:** Rust、chrono、标准库 IsTerminal、现有 OOS 序列化契约。

用户已批准：窗口与起始基准价、联合上下概率及方向、预测时间、结算终点、未校准/OOS/研究限制；结算展示实际结果。方向仅解释冻结联合概率的较大一侧，50% 明确为无倾向；不新增信心分级或交易信号。

## Task 1 — 纯投影和回归测试

Create `crates/trading-research/src/fixed_joint_oos_display.rs`，export 于 `lib.rs`。
先写失败测试：上下/50%/无效概率、目标终点不是预测时间+10分钟、正常跳过启动前窗口、缺失/平价结算、倒计时过期与恢复预测。运行 `cargo test -p trading-research --lib fixed_joint_oos_display`，再实现最小纯渲染函数。不对无效数据输出50%。

## Task 2 — 二进制接入

Modify `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`。
替换 epoch-ms/debug 状态行；卡片只显示联合概率。使用 stdout IsTerminal 控制单行刷新，状态/事件前收起倒计时行，恢复账本时展示仍待结算预测，退出时换行。所有概率从账本读取，保留退出/错误语义。当前进程不重启。

## Task 3 — 验证与操作说明

更新 `docs/operations/fixed-joint-future-oos.md` 的显示语义。
运行 research lib、architecture_boundaries、workspace check、fmt、脚本 bash-n 和静态测试；构建 research release 并 --validate-only 校验冻结 artifact。核对 model SHA 与 build SHA 不变，不擅自提交/推送/重启。
