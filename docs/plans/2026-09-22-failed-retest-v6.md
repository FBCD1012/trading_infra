# FailedRetest Future OOS V6 实施计划

1. 为状态边界、拒绝恢复、结算三分和方向指标添加失败测试。
2. 在事实构建器中冻结第二波攻击，并把终态证据窗口移动到 `RETESTING` 之后。
3. 让 ledger 接受 V6 身份；事件 episode 使用 `failed_retest_features.v2`。
4. 从持久化拒绝恢复已尝试 checkpoint，并使用稳定拒绝 ID。
5. 扩展报告和 CLI 进度结构，分开显示待结算与不可用结算。
6. 将启动脚本默认目录升级到 V6，保留 V5 数据不变。
7. 运行定向测试、workspace 检查、release 构建及脚本验证。
