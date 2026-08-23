# M4 历史研究链退休设计

## 目标

保留当前固定十分钟 M4 Dual-head 推理、Future OOS 数据积累及既有 Dual-head 模型 artifact
读取能力，退休已经失败或不再承担运行责任的 M4 数据重建、统一模型训练、恢复训练和阶段结构
实验链。历史样本、模型和输出目录不删除。

生产代码净减少目标为至少 2,500 行；若静态编译依赖证明无法达到 1,500 行，则停止删除并重新
审计，不用零碎抽取冒充本批成果。

## 保留边界

- `M4DualHeadProbabilityModel` 的 JSON schema、验证和预测数学。
- M4 Future OOS identity/state/report/event CSV schema 与写入顺序。
- `ten-minute-m4 oos init|update|status` CLI 及启动脚本终端输出。
- 当前冻结模型 `m4_dual_head_blended_model_v3.json` 的加载与哈希验证。
- M4 概率指标与当前 OOS 报告。
- 历史文件、模型、样本、日志和未跟踪数据。

## 退休边界

- 普通统一 M4 的 dataset/build/train/status/release gate。
- Recovery ledger、recovery artifact 构建与 status。
- Recovered training 与恢复数据集物化。
- Dual-head 重新训练、训练比较和训练 status；保留训练产出的冻结模型协议与推理。
- Phase Structure 训练与 status。
- 只服务上述命令的 CLI 参数、分发、打印函数和专项测试。

退休代码通过 Git 标签与退休清单恢复，不通过保留不可达模块恢复。旧 artifact 的原始字节仍然
保留；运行时只读取当前 Dual-head 模型，不重新生产历史训练结果。

## 实施方式

采用编译器驱动的叶节点删除：先用架构测试锁定唯一受支持的 M4 CLI 表面，再删除命令分发和
公开导出，随后从叶模块向内删除不再被 Future OOS 引用的模块。若某个历史类型仍被当前模型
加载或 OOS 使用，则移动到最小协议所有者或继续保留，不改变序列化字段。

不改 M2/M3、Path Risk、Crowd Entry，不改配置和结算规则。

## 验证与回滚

- 先让 CLI 门禁因历史命令仍存在而失败，再删除实现使其通过。
- M4 Dual-head 固定输入预测必须逐位保持一致。
- M4 Future OOS 初始化、幂等更新、重启恢复、结算与 CSV 黄金输出必须通过。
- 当前 M4 启动脚本测试必须通过。
- 旧冻结 Dual-head artifact 必须仍能加载。
- 执行 workspace fmt/check/test、架构门禁和生产代码量统计。
- 单独提交退休清单与代码，任一问题可回退该提交；不触碰数据库和数据目录。

