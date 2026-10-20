# 入场后 10 分钟同墙实时候选采集交付

## 结论

现有多链采集入口已经接入一条新的研究链路：使用同一个已持久化的 Binance `aggTrade` 事实源，按真实判定时点选择入场成交，再按该成交的事件时间向后精确持有 10 分钟，最后与同一窗口的 V2 墙生命周期证据配对。

这条链路只收集和核对事实，不产生交易指令，也不把旧的固定窗口概率冒充成“入场后 10 分钟”概率。

## 数据合同

- 判定时点：窗口 `T0 + 181s`。
- 入场：判定时点之后第一笔已经写入 Raw Tape 的聚合成交，最多允许晚 2 秒。
- 结算：入场成交事件时间 `+600s` 后第一笔已持久化聚合成交，最多允许晚 2 秒。
- 成交身份：交易所聚合成交 ID、本地 ingress sequence、连接代际、接收时钟、持久化时钟、payload SHA-256。
- 墙证据：只接受已经封存且校验通过的 `same_wall_process.v2` 投影，并且至少一侧确实存在同墙生命周期证据。
- 断流、ID 缺口、代际变化、缺少持久化身份或持仓期间重启：明确拒绝，绝不补造连续行情。
- 最终记录：`logs/continuous_depth_collection_v3/continuous_depth/entry_wall_v1/windows/<T0>.json`，采用不可覆盖写入。

## CLI

现有多链 CLI 增加一条固定行，不滚屏：

```text
入场后10m 已结算44｜待结算1｜拒绝10｜同墙合格54｜最新 84923.00→84923.30 上涨
```

旧报告没有这一协议时显示“待升级/未采集”，不会显示成零样本。

## 性能与关闭

- 普通成交轮询和重复 HTTP 快照只推进内存状态，不反复 `fsync` 报告。
- 只有候选注册、结算、拒绝和关闭会发布这条链路的报告。
- 同一上游异常持续存在时只记录一次；恢复后再次异常才形成新的断点。
- Ctrl-C 会先关闭过程采集，再把尚未完成的 10 分钟持仓封存为明确拒绝；两条关闭动作都会被尝试，不会因为第一条失败而跳过第二条。

## 验证

- 新增/相关 Rust 专项测试：58 个通过。
- CLI 与启动器 Python 集成测试：15 个通过。
- `cargo check --offline --workspace --all-targets`：通过。
- release 版 `fixed_joint_probability_oos` 与 `shock_candidate_oos`：构建通过。
- 全工作区测试中，本功能及其依赖测试均通过；仓库仍有两条既存架构门禁失败：一个未跟踪历史研究二进制尚未初始化统一 Trace，以及全仓直接终端写入数量高于旧迁移基线。本次链路没有新增 `println!/eprintln!`。

## 启动

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_multichain_collection_live.sh
```
