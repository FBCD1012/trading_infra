# README 与 v0.3.0-research 发布设计

## 目标

让 README 以当前受支持入口和协议为准，并发布与系统真实成熟度一致的 GitHub 预发布版本。

## 范围

- 当前版本标识为 `v0.3.0-research`，明确 `Research-only`、`dry_run` 和 `NO TRADE` 边界。
- 把联合概率 Future OOS 一键入口放到快速启动首位。
- 记录联合模型只融合 M2/M3 与 Path Risk；墙 V2.1 只采集结构事实，尚未进入概率。
- 记录墙 V2.1 的非等距累计拓扑、多尺度密度、连续三快照确认、V2 API、持久化和性能门槛。
- 保留通用 Liquidity V1 API 与墙 V2 API 的职责区别，避免误删仍受支持的运行接口。
- 修正章节编号、数据目录和当前设计文档链接。
- GitHub Release 使用 `v0.3.0-research` 标签并标记为 Pre-release，不附带本地模型、日志或研究数据。

## 验证与发布

README 中的脚本和接口必须在仓库中存在；Markdown 不得出现无效相对链接。提交前运行格式、工作区检查、完整测试和脚本语法检查。提交推送后，从该提交创建 GitHub Pre-release，并验证标签、目标提交和远端页面。
