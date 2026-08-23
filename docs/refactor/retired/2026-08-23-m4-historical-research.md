# M4 历史研究生产链退休清单

日期：2026-08-23

## 退休范围

- 普通统一 M4 数据集、训练、基线比较、报告和候选发布。
- M4 Recovery artifact、恢复数据集和恢复训练。
- M4 Dual-head 重新训练与训练比较；冻结模型推理继续保留。
- M4 Phase Structure 开发实验。
- 上述能力对应的 CLI、显示函数和专属生产者测试。

最后包含完整实现的恢复点为 `f60d533`；项目级恢复标签为 `pre-refactor-20260817`。

## 保留替代

- `ten-minute-m4 oos init|update|status`
- `M4DualHeadProbabilityModel` 读取、哈希验证与预测
- `ten-minute-m4-dual-head-model.v2`
- `ten-minute-m4-future-oos-identity.v1`
- `ten-minute-m4-future-oos-state.v1`
- `ten-minute-m4-future-oos-report.v1`
- `ten-minute-m4-future-oos-event.v1`

历史 artifact、CSV、JSON、样本和日志未删除。需要恢复历史训练生产能力时，从 `f60d533`
恢复代码，不从运行数据目录复制或重建实现。

## 验证证据

- Dual-head 固定输入、双阶段独立参数与 artifact identity 回归。
- Future OOS 初始化、幂等更新、重启恢复、结算和 CSV 输出回归。
- M4 CLI 与长期启动脚本回归。
- 架构边界和全工作区编译。

