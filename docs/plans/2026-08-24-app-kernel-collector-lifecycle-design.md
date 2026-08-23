# App 六类采集器与 Kernel 结算骨架统一设计

## 目标

统一 Ten-minute Pricing、Cross-market Probability、Poly Two-leg、Alpha Context、Microstructure 和 Alpha Paper 六类研究采集器中重复的 Settlement Kernel 生命周期，同时保持策略数学、动态配置、持久化 schema、结算身份和历史数据不变。

本里程碑分两批实施，生产 Rust 代码净减少目标为 2,500–4,000 行。不得通过删除有效测试、压缩代码格式、隐藏动态字段或迁移历史数据来达成减码。

## 当前问题

六类采集器的领域样本不同，但都重复承担以下责任：

1. 从领域状态创建待结算样本；
2. 生成并校验 settlement ID、目标时间和最大允许延迟；
3. 构建 Settlement Kernel task draft；
4. 注册任务并处理重复注册；
5. 在重启后恢复或忽略已经由 Kernel 接管的历史 pending 状态；
6. 接收 acknowledged result；
7. 解码、校验并幂等写入领域 CSV；
8. 维护错误上下文、及时/迟到状态和显示统计。

这些重复实现增加了恢复遗漏、结算身份漂移、迟到规则不一致和重复写入的风险。

## 采用方案：共享生命周期，保留领域适配器

在 `trading-runtime` 的 App 层建立模型中立的 Kernel 研究采集生命周期。共享骨架只负责状态推进和 Kernel 协议，不理解概率、Alpha、盘口或路径数学。

```text
领域采集器生成样本
  -> 领域适配器构建 versioned payload
  -> 共享生命周期校验身份与时间
  -> Settlement Kernel 注册
  -> acknowledged result 幂等分发
  -> 领域适配器解码并生成原有 CSV 行
  -> 原有路径和 schema 持久化
```

不建立包含所有字段的巨型枚举，也不要求六类样本共享一个数据结构。共享接口应围绕最小责任定义：任务草案、结果适配、幂等身份和领域 sink。

## 共享责任

- Kernel task 注册和重复注册处理；
- settlement ID、目标时间、payload protocol 和最大延迟的共同校验；
- acknowledged result 的协议检查和一次性分发；
- 通用的恢复/接管语义；
- 迟到证据、缺失证据和永久失败的统一错误分类；
- 通用日志上下文与生命周期计数；
- 共享测试 fixture 和等价性断言。

## 保持领域独立的责任

- 样本字段和采集条件；
- 所有配置字段及其动态可调行为；
- 概率、特征、Alpha 和研究数学；
- payload 与 result 的 versioned schema；
- settlement ID 的现有外部字符串结果；
- CSV/JSON/SQLite 的路径、表头、字段顺序和数值格式；
- 领域特有的 MFE/MAE、方向、阶段、多腿和校准历史更新；
- 终端文案和研究报告字段。

共享骨架不得读取领域配置，也不得根据采集器类型硬编码分支。

## 兼容与历史状态

Kernel 已经拥有的新任务继续由 Kernel 恢复。旧 `.pending.json` 或其他历史 pending 文件保留原字节，不迁移、不删除、不重新写入；采集器仍需遵守目前“Kernel 模式不接管退休 pending 队列”的行为。

所有 CSV、JSON 和 SQLite schema 不升级版本。已有 Settlement Kernel 表和 task/result JSON 不改变。若为了内部抽象需要新 Rust trait 或 wrapper，它们不得出现在外部序列化结构中。

## 分批实施

### 第一批：骨架与两个代表性采集器

迁移：

- Ten-minute Pricing；
- Cross-market Probability。

这两个采集器覆盖普通固定周期样本、概率输出、acknowledged result 驱动的校准历史和较完整的幂等路径，适合验证抽象边界。

第一批目标净减少 1,000–1,600 行生产代码。通过全部等价性门禁后才能开始第二批。

### 第二批：其余四类采集器

迁移：

- Poly Two-leg；
- Alpha Context；
- Microstructure；
- Alpha Paper。

第二批目标净减少 1,500–2,400 行生产代码。多腿阶段、Alpha excursion 和 paper fill 等领域规则继续留在各自适配器。

## 测试门禁

每个采集器迁移前先冻结黄金输出，迁移后必须证明：

- 固定输入生成完全相同的 settlement ID；
- target timestamp 和 max lag 相同；
- Kernel task kind、payload version 和 payload JSON 相同；
- acknowledged result 解析与及时/迟到判断相同；
- CSV 表头、字段顺序、数值格式和 append 行字节一致；
- 重复 acknowledged result 不产生重复行；
- 重启后 Kernel pending 任务不丢失、不重复注册；
- 旧 pending 文件原字节不变；
- 动态配置修改仍在下一次构建任务时生效；
- Kernel 的晚到价格、重试、隔离和幂等测试继续通过。

每批还必须通过格式检查、Workspace 全目标检查、全量测试、架构边界测试和启动脚本测试。

## 减码验收

分别统计：

- 生产 Rust LOC；
- 测试 Rust LOC；
- 配置与脚本 LOC；
- 六类采集器和 settlement adapter 的局部 LOC。

第一批若净减少不足 800 行，应暂停第二批并重新评估抽象是否只是在搬运代码。整个里程碑若净减少不足 2,000 行，不得声称达到预期减码效果。

## 错误处理

共享生命周期返回结构化错误类别，但保留原有错误文本所需的领域上下文。缺失或陈旧结算证据不得被当作成功；协议不匹配不得静默降级；领域 sink 写入失败不得提前确认 Kernel 结果。

## 回滚

设计、共享骨架、第一批迁移、第二批迁移和最终清理分别提交。任一采集器等价性失败时，只回退该采集器迁移提交；SQLite、模型、日志、CSV 和历史 pending 文件不随代码回滚删除。
