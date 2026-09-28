# FailedRetest Future OOS V6 设计

## 背景

V5 已经证明事件驱动采集链、十分钟结算和动态 Wall 旁路能够持续运行，但首个真实 Future OOS 时段暴露出三类不能靠调阈值掩盖的问题：

1. `RETESTING` 之后仍使用进入该状态之前的成交，第二波攻击证据被重复用于“进入重测”和“判定重测结果”。
2. 截止期失败没有在重启时恢复到内存去重集合，且报告把已不可结算样本算成待结算。
3. 汇总指标混合 UP/DOWN 恢复方向，掩盖明显的方向不对称。

## 决策

### 1. 状态边界成为因果边界

- `RECLAIMED -> RETESTING` 的第二波攻击只使用 `RECLAIMED` 首次观测之后、当前截止点之前的成交。
- 一旦进入 `RETESTING`，第二波攻击冻结在 `RETESTING` 首次观测时刻。
- `RETESTING -> FAILED_RETEST/BREAKTHROUGH` 的穿越、承接和回收证据只使用 `RETESTING` 之后的新成交。
- 没有状态边界后的新成交时，不允许终态迁移。

这保证同一笔成交不会同时承担状态进入和状态确认两个角色。

### 2. 协议升级而不是覆盖 V5

- 顶层身份升级为 `shock_candidate_future_oos.v6`。
- 特征协议升级为 `failed_retest_features.v2`。
- 默认输出改为 `logs/shock_candidate_future_oos_v6`。
- V5 文件保持只读，不能合并到 V6 指标。

阈值仍来自既有 prior-only 冻结训练集。本次不根据 V5 OOS 结果挑选新数值；V6 首先修复证据边界。吸收率过高继续作为候选选择问题观察，待积累 V6 后另开阈值协议。

### 3. 结算状态三分

每个 checkpoint 只能属于：

- `settled`：已有合法十分钟结算；
- `unavailable`：已有唯一的 `SETTLEMENT_DEADLINE_MISSED` 拒绝；
- `pending`：既未结算也未被判定不可用。

运行时从持久化拒绝记录恢复 `attempted_settlements`，拒绝 ID 对 checkpoint 稳定，不再包含重启后的当前时间。

### 4. 方向拆分

报告增加 `settlements_by_state_and_recovery_direction`，每组至少输出样本数、正确数、命中率、平均对齐收益 bps。总计可以保留，但不能用总计代替方向组判断。

## 非目标

- 不把 V6 升级宣传为已有 Alpha。
- 不修改十分钟结算定义、行情传输层或 Wall 引擎。
- 不根据昨晚的 Future OOS 标签优化阈值。
- 不停止当前仍在运行的 V5 进程。

## 验收

- 单元测试证明终态判断不再读取 `RETESTING` 前的成交。
- 重启测试证明相同 checkpoint 不会重复写截止期拒绝。
- 报告测试证明 pending/unavailable 互斥且方向统计正确。
- library、binary、workspace check、release build、启动脚本测试全部通过。
