# 验证记录

日期：2026-08-28。隔离分支：`codex/retire-alpha-archive`。
原始基线：`41f219b0db06580d02ea10b4bc31b4ffefca5d8f`。
归档恢复点：`f3776bd`（保留原源码；之后的运行退休变更可单独回滚）。

## 验证结果

- 修改前 Alpha 集成基线：59 通过。
- 退休测试在修改前：旧配置仍可注册退休规则，3 个预期失败；历史 ID 往返测试通过。
- 新纸面登记保护在实现前：退休信号仍能登记，预期失败已重现。
- 修改后 Alpha 集成：47 通过；13 个退休规则专属执行测试保留在归档原文件，不再作为当前规则执行。
- 退休/归档集成：6 通过，覆盖四类配置入口、别名、旧 enabled 回退、直接注册器构造、其余规则参数、历史 ID 与源码校验。
- runtime 单元测试：650 通过；包含旧候选拦截、新纸面登记拒绝、历史退休 pending 反序列化与结算、现有 Kernel 恢复/幂等测试。
- `cargo fmt --all --check`：通过。
- `cargo check --offline --workspace --all-targets --quiet`：通过。
- `cargo test --offline --workspace --all-targets --quiet`：退出码 0；使用默认 feature 集合，仓库已有 ignored 测试未强制执行。
- `git diff --check`：通过。
- manifest 30 个文件：SHA-256 全部一致；11 个专属规则文件共 790 行，已从运行模块移出。

测试使用无调试信息配置（`CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`），复用 project-structure-refactor 的 debug 构建缓存以控制磁盘占用；没有替换 release 二进制。

首次 runtime 回归中 5 个临时端口测试受沙箱限制；获准后在沙箱外复测通过。另有旧测试 fixture 引用已退休规则，改用保留规则后通过；通用测试断言没有因退休而取消。

## 边界复核

- 配置解析、注册器、候选选择和新纸面任务登记分别阻止退休 ID 重新激活。
- 旧 ID、元数据、历史报告、共享特征和已登记结算处理不删除。
- R2S-HQ、R2S-ST-FAR、S2C-SHORT-OI-DEPTH-CVD、MSR-REV-LONG 实现文件无改动。
- 主目录原有未提交文件/未跟踪研究资产不动；现存退休工作树草稿不动。
- 未合并、未推送、未启动或停止真实服务、未训练或替换模型。
- 源码退休只有集成、构建、重启之后才影响实际运行；不是在线热更新。

本次没有重新评估被退休策略的收益表现；退休依据是用户明确的维护范围选择。
