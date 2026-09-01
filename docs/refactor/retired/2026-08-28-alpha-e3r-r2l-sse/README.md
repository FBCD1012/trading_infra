# E3R / R2L / SSE 退休归档

日期：2026-08-28。原始提交：`41f219b0db06580d02ea10b4bc31b4ffefca5d8f`。

按用户要求退出运行，不代表本次重新验证了这些策略的统计优劣。

## 已退休的 11 条规则

- E3R：LONG、LONG-PB-CONFIRM、SHORT、SHORT-PB-CONFIRM。
- R2L：HQ-PB-DEEP、HQ-PB-DEEP-CONFIRM、HQ-ST-UPPER、PB-DEEP、ST-FAR。
- SSE：LONG-CONT、SHORT-BREAK。

## 目录内容

- `source/`：按原路径保存的源代码与上下文。11 个规则实现逐字节保留；同时保存原测试、注册器、配置实现、共享匹配函数、历史身份和相关说明。
- `alpha-config.before.yaml`：退休前配置的 Alpha 段，不包含其他业务配置。
- `manifest.json`：原路径、归档路径、SHA-256、退休名单、13 个转入归档的专属执行测试名单。
- 本目录不是 Cargo workspace 成员，也不通过 path/include 挂回运行模块。不要直接启动归档源码。

## 运行变化

移除 11 个规则模块及仅供它们使用的匹配函数。旧配置中的对应 ID 仍可读取，但不能在 live/paper/research/enabled 中重新激活。注册器直接构造、候选选择和新的纸面任务登记也会拒绝退休 ID。启动统计只计实际可注册规则。

R2S-HQ、R2S-ST-FAR、S2C-SHORT-OI-DEPTH-CVD、MSR-REV-LONG 的规则代码与参数未改变。

## 为什么仍能搜索到旧名称

`AlphaRuleId` 的 15 个历史枚举、标签、JSON 解析、元数据及历史报告/离线 ruleset 计算保持兼容。共享波段、回撤、阶梯、成交和盘口事实继续供数据采集/研究使用；它们不是退休的交易执行规则。

通用历史信号、盘口确认、schema、排名、结算测试仍运行；只有明确依赖已退休规则执行的 13 个测试转入本目录的原始 `tests/alpha.rs`。没有删除样本、CSV/JSON/SQLite、模型文件、待结算任务或其他工作树。

## 恢复

1. 先验证 manifest 中每个文件的 SHA-256，或运行仓库的 `alpha_retirement` 归档完整性测试。
2. 在新的隔离分支查看原提交；将所需归档源文件按 original_path 恢复。
3. 对注册、配置和退休保护做明确的重新启用变更，而不是仅复制一个规则文件。
4. 不要把整套旧上下文文件覆盖到已有后续改动上。回归通过并另行批准后再发布。

## 部署边界

这是源代码退休，不是运行中进程热更新。没有停止或重启任何服务，没有替换 release 二进制，没有改动 main 的未提交文件。只有合并、重新构建和重启后的程序才采用新注册集合。
