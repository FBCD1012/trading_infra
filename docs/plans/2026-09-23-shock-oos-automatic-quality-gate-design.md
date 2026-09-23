# Shock OOS 自动质量门禁设计

## 目标

让反扫候选 Future OOS 在任一必需行情链路失去 execution-grade 质量时自动停止生成派生样本，等待上游恢复并稳定后再从下一个完整事件开始采集。Raw Tape 始终继续记录可收到的原始帧和显式缺口。

本次只处理运行编排、样本资格和 CLI 投影，不改变 Wall、EventShock、FailedRetest V6 的触发阈值、特征算法、标签或结算逻辑。

## 质量合同

联合样本的必需输入为 depth、aggTrade、bookTicker 和 futures。liquidation 以连接健康为准，不以“最近必须发生清算事件”为新鲜度条件。OI 继续展示健康状态，但不是 V6 联合样本的硬门禁。

运行状态机：

```text
WARMING_UP
  -> FULL_GRADE_STABILIZING
  -> COLLECTING
  -> DEGRADED_GRACE
  -> PAUSED
  -> COOLDOWN
  -> FULL_GRADE_STABILIZING
```

- 必需输入异常后进入 10 秒宽限期；宽限期内不启动新事件，已经冻结的事件继续结算并标注真实质量。
- 10 秒后仍未恢复，停止 OOS 派生进程，但保持 Liquidity 和 Raw Tape 运行。
- Binance REST 处于显式冷却时，恢复等待直接采用网关 `cooldown_until_ms`；其他错误采用 5/10/30/60 秒有上限退避。
- 上游恢复后必须连续 30 秒满足完整质量合同，并重新完成 Wall 预热，才允许从下一个完整事件开始采集。
- 跨缺口、恢复前、恢复稳定期内形成的窗口不补写成联合样本。

## 样本资格

保留三类互斥资格：

- `QUALIFIED_JOINT`：成交和盘口证据完整，可进入联合模型研究。
- `TRADE_BASELINE_ONLY`：成交证据有效，但盘口证据不完整；只进入成交基线，不进入 Wall/V6 联合训练或 OOS 评分。
- `QUARANTINED`：关键输入、因果身份或结算质量不满足要求，不进入任何训练/评分集合。

原始 JSONL、Raw Tape 和既有记录保持追加式、不可改写。新增质量账本只记录记录身份、资格、原因、判定协议和构建身份。重复扫描必须幂等；不得通过删除原始证据来“清洗”数据。

## CLI

CLI 只投影权威状态，不自行推导模型结论。默认固定区域显示：

```text
运行状态    COLLECTING / DEGRADED_GRACE / PAUSED / COOLDOWN / RECOVERING
恢复倒计时  00:28（原因：DEPTH_UNAVAILABLE / REST_418_COOLDOWN）
Raw Tape    5/5 durable · lag=0 · gap=1
成交基线    有效 / 待结算 / 隔离
Wall联合    有效 / 待结算 / 隔离
V6联合OOS   合格事件 / 独立10m / 待结算 / 隔离
阻断项      depth REST重建不可用；恢复稳定 12/30s
```

不再将 `920/1000` 称为训练进度；920 是结算事件数，真正独立十分钟窗口必须单独展示。状态不变时原地刷新，不刷屏；状态迁移、停采、恢复和不可恢复错误保留一条明确日志。

## 关闭与恢复

脚本负责组合和监督，Rust 运行时仍拥有样本、结算和显示语义。监督器只向 OOS 进程发送正常终止信号，并等待锁与 checkpoint 完成；不得杀死共享网关或 Liquidity/Raw Tape。Ctrl-C 时按 OOS、Liquidity（仅本脚本拥有时）、共享网关（仅本脚本拥有且明确配置时）的顺序退出。

## 验证

- 单元测试覆盖状态迁移、宽限、冷却截止时间、退避和 30 秒稳定恢复。
- 启动脚本测试覆盖上游复用、单流失效、OOS 停止、Raw Tape 保持、恢复重启和 Ctrl-C。
- 质量账本测试覆盖三类资格、原因稳定性、幂等扫描及原始文件不变。
- CLI 快照测试覆盖收集、宽限、冷却、恢复和合格/隔离计数。
- 最终执行格式检查、相关 crate 测试、启动脚本测试和 workspace 检查。
