# Crowd Entry V5/V6 Dual Shadow 执行链退休清单

日期：2026-08-24

## 退休范围

- V5/V6 配对机会状态机、首次就绪冻结和同帧比较控制器。
- Dual Shadow CSV 写入器、运行状态写入器和五个运行输出路径所有权。
- Settlement Kernel 的 Dual Shadow 任务注册、解析适配和交付路径。
- 四个仅验证上述执行责任的专属测试目标及四个已失效配置项。

最后包含完整结算执行实现的提交为 `2d00f7a`；完整运行控制器可从提交
`e00aad3` 的父提交恢复。项目级恢复标签为 `pre-refactor-20260817`。

## 明确保留

- V5 基础 Monte Carlo 的预测、CSV 记录和固定十分钟结算。
- V6 Joint Path 的预测、冻结、CSV 记录和固定十分钟结算。
- V5 与 V6 的独立协议、模型数学、artifact 和输出目录。
- 历史 Dual Shadow runtime state、evaluation、first-ready、comparison、settlement
  payload/result 的只读 schema；历史 CSV、JSON、SQLite 和日志文件不删除。
- 旧 YAML 中四个 Dual Shadow 字段仍可被解析并安全忽略，但新配置不再输出这些字段。

## 验证证据

- V5 Monte Carlo 35 项专项回归通过。
- Crowd Entry settlement 22 项和 Settlement Kernel 端到端重启/重放回归通过。
- V6 Joint Path contract、lifecycle、replay 与运行时方向回归通过。
- 历史运行状态、evaluation、settlement payload/result 反序列化测试通过。
- 架构门禁禁止运行时重新出现 Dual Shadow 控制器、记录器或结算注册符号。

本批从上一测量点 110,085 行降至 108,460 行生产 Rust，净减少 1,625 行；
相对基线 120,894 行累计减少 12,434 行。此退休不代表 V5 或 V6 模型退休。
