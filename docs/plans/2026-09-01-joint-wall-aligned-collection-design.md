# 联合概率与 Wall V2 对齐采集设计

## 目标

在不改变当前联合概率推理、终端文案和 Future OOS 台账的前提下，将 Wall V2 事实按相同十分钟窗口、M2/M3 观察时点写入独立的对齐数据集，为后续全量重训和残差增强训练提供无泄漏样本。

## 已确认约束

- 当前 `M2 + M3 + PathRisk` 联合模型继续冻结并输出。
- 主 CLI 只显示联合概率、窗口状态、结果结算和累计质量，不显示墙体。
- Wall V2 由 Liquidity Runtime 维护唯一订单簿和生命周期，不允许研究进程重复连接 Binance 或重建第二份盘口。
- 墙体事实只用于采集，不立即参与概率、不改变方向、不启用交易。
- `Unresolved`、`Unavailable` 和证据不完整必须原样保存，不能映射成零或“没有墙”。
- 旧联合 OOS、联合影子、旧墙状态和深度研究流完整归档；新旧 schema 不混写。

## 架构

```text
Binance depth / bookTicker / aggTrade
                  |
          Liquidity Runtime
          /               \
   PathRisk facts       Wall V2 facts
          \               /
        Joint aligned collector
                  |
   M2 snapshot + M3 snapshot + settlement
                  |
      joint_wall_aligned_events.v1
```

Liquidity Runtime 是唯一实时事实源。联合采集器只按 observation ID 和 as-of 时间读取已经发布的快照，不参与盘口维护。持久化使用独立输出目录和原子替换；写入延迟不能反向阻塞 Liquidity Runtime。

## 对齐事件

每个十分钟窗口保存一条可增量完成的事件：

- T0：窗口开始、结算线、窗口身份。
- T+2m：M2 概率、PathRisk M2、Wall V2 M2 快照引用和派生事实。
- T+3m：M3 概率、PathRisk M3、Wall V2 M3 快照引用和派生事实。
- T+10m：结算价格、实际 UP/DOWN、平局状态。

墙体字段只保存可审计事实：方向、价格、连续距离 BPS、相对名义金额、邻域中位数倍数、生命周期、解释枚举、成交/撤单/补回数量、数据连续性、新鲜度、归因完成状态、证据枚举和来源 observation ID。禁止保存或恢复 `spoof_score`、`absorption_score`。

## 故障隔离

- Wall V2 缺失：联合概率照常输出；采集事件标记 `wall_status=Unavailable`。
- Wall V2 未决：保存 `Unresolved`，不阻断基础模型。
- 联合概率上游缺失：遵循现有 Future OOS 准入规则，不伪造预测。
- 数据陈旧或时钟越界：拒绝墙体对齐，记录结构化原因。
- 持久化失败：联合 CLI显示现有概率；错误写入后台日志和健康状态，不修改概率。

## 训练策略

积累足够数据后并行训练两个候选：

1. 全量联合重训：`M2 + M3 + PathRisk + Wall V2`。
2. 残差增强：冻结当前联合概率，在 logit 空间只学习 Wall V2 增量。

当前基础模型始终作为同时间戳对照。候选只有在 Future OOS 同时改善 Brier、Log Loss 和高置信错判，并且没有显著破坏原有正确 DOWN 事件时才允许替换。

## 归档

切换前创建只增不改的归档目录，包含：

- 当前联合概率 Future OOS 目录。
- 当前联合影子目录。
- 联合上游日志。
-旧墙状态文件。
- 已有 `depth_compact_v1` 研究流的 manifest 清单；原始大文件保留原位，不重复复制。

归档生成 SHA-256、文件大小、修改时间、Git commit、模型 identity 和数据截止时间。归档完成后不删除原始数据，新采集写入新的版本目录。

## 验收

- CLI 黄金输出与当前版本逐字一致，不出现 Wall 文案。
- 基础联合概率对固定输入逐位一致。
- M2/M3 墙体快照严格满足 as-of 时间且属于同一窗口。
- Wall 缺失不会阻断联合概率。
- 旧数据归档可校验、可读取、未删除。
- 新旧数据目录和 schema 完全隔离。

