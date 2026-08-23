# Crowd Entry Dual Shadow 比较链退休设计

## 目标

删除 Crowd Entry 中已经完成验证责任的 V5/V6 Dual Shadow 比较生命周期，同时完整保留：

- V5 基础蒙特卡洛推理、冻结与固定十分钟结算；
- V6 Joint Path 输入、推理、Shadow/Formal 状态和固定十分钟结算；
- V5、V6 各自独立的概率输出、持久化和恢复；
- 所有历史 Dual Shadow CSV/JSON/SQLite 文件；
- 历史 Dual Shadow schema 的只读反序列化和审计能力。

本批不创建 V6.3，不改变任何概率数学，不把 V6 切换为 Formal，不删除模型 artifact 或研究数据。

## 删除的运行责任

- Dual Shadow opportunity/TTL 状态机；
- V5/V6 first-ready 双冻结与 comparison freeze；
- Dual Shadow evaluation、first-ready、comparison、settlement 写入器；
- Dual Shadow runtime JSON 状态写入和重启恢复；
- Dual Shadow 专属 Settlement Kernel task、adapter、resolution 和 delivery；
- snapshot processing 中为比较链重复计算/复用 V5 的分支；
- runtime 中的 controller、recorder、state store 和 reconciliation；
- `dual_shadow_*` 配置的运行校验和示例配置项。

## 保留的历史审计边界

建立只读 `dual_shadow_archive` 模块，保留历史文件所需的 versioned 数据结构和 schema 常量。该模块只允许：

- 从显式路径读取历史 JSON 状态；
- 反序列化历史 evaluation、first-ready、comparison 和 settlement 行/记录；
- 校验已知 schema version；
- 供离线测试或未来审计工具调用。

该模块不得创建新 opportunity、冻结新比较、写新 CSV、注册 Settlement task 或进入实时 `RuntimeState`。

旧配置字段在反序列化时由兼容容器接受并忽略一个版本，避免用户旧配置启动失败；运行配置结构和 `config.yaml` 示例不再暴露或执行这些字段。弃用兼容不得重新启用比较链。

## 数据流变化

退休前：

```text
V5 -> 独立概率/结算 ─┐
                     ├-> Dual Shadow opportunity -> 双冻结 -> 比较结算
V6 -> 独立概率/结算 ─┘
```

退休后：

```text
V5 -> 独立概率 -> 独立冻结/结算
V6 -> Joint Path 独立概率 -> Shadow 或 Formal 独立冻结/结算
历史 Dual Shadow 文件 -> 只读 archive schema
```

## 协议与行为门禁

- V5 固定 seed 的概率、路径分类、冻结字段和结算结果逐值不变；
- V6 固定 seed 的 Joint Path 概率、artifact 协议和结算结果逐值不变；
- Crowd Entry 正式输出源不因本批改变；
- `joint_path_mode` 保持现有配置语义；
- 历史 Dual Shadow 文件不得移动、截断、重写或删除；
- Settlement SQLite 中已有历史 Dual Shadow task/result 保留，可由通用 trace/check 工具查看；新运行不再注册此类任务；
- 旧配置中的 `dual_shadow_*` 字段不得导致启动失败，也不得产生任何运行状态。

## 减码预算

受影响生产文件当前原始体量约 6,734 行，其中三个 Dual Shadow 专属实现共 929 行。散布在 runtime、settlement、journal、recorder 和配置中的比较分支预计可删除 700–1,200 行。

新增历史只读 schema/loader 和兼容测试预计 180–350 行。生产 Rust 净减少门槛为 1,000 行，目标为 1,200–1,800 行。若净减少不足 1,000 行，必须报告保留代码的具体审计责任，不得删除历史读取能力凑数。

## 测试

- 先增加失败的架构测试，禁止生产 Runtime/Settlement 引用 Dual Shadow 执行类型；
- 保留历史 fixture，证明旧 state/evaluation/comparison/settlement 能反序列化；
- V5 Monte Carlo 固定 seed 回归；
- V6 Joint Path 固定 seed、artifact 和 lifecycle 回归；
- Crowd Entry forecast process 回归，证明不再创建 Dual Shadow 文件；
- Settlement Kernel 回归，证明 V5/V6 当前协议仍可注册、恢复、结算和幂等交付；
- 配置兼容测试，证明旧字段可读取但被忽略；
- Workspace 全目标检查、全量测试和启动脚本测试。

## 提交与回滚

1. 设计与黄金门禁；
2. 历史只读 schema；
3. runtime 比较链删除；
4. settlement/recorder/config 清理；
5. 测试清理、减码审计与退休清单。

每步独立提交。回滚代码不得删除重构后继续产生的 V5/V6 数据，也不得恢复或覆盖历史日志。
