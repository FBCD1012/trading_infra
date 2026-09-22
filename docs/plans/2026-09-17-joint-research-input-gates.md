# Joint research input gates implementation plan

**Goal:** 按冻结价格/成交流模型依赖验收输入，取消不相关盘口执行门禁的整窗误伤。

**Architecture:** 复用 FeedObserver 的连接生命周期，在 V1 API 根部添加可选 agg_trade_transport 元数据（旧读取器兼容，新 OOS 不猜测未知连接）。冻结窗口绑定源 run 与 connected_at；零成交秒沿用 RAW 采集器已有价格/零流量算法及3000ms事件年龄界限；2秒快照新鲜度与计算截止保持不变。模型不重训；新 OOS 协议/目录隔离旧版。

**Tech Stack:** Rust、serde、现有 HTTP client/FeedObserver、Bash3.2 启动器、Python隔离进程测试。

## Task 1 — 回归测试先行

在 fixed_joint_oos 测试添加盘口 execution_grade=false 不淘汰成交流窗口、2.462秒静默价格延续/零流量与离线特征一致、超过RAW3秒仍拒绝、缺少连接元数据/断线/重连拒绝、旧目录身份拒绝、质量恢复等待下窗。runtime测试新增FeedObserver连接快照与重连证据，不触动已有错误分类。以可编译的现有API写失败断言，再添加契约字段后扩展证据测试。

Run `cargo test -p trading-research --lib fixed_joint_oos`，先确认失败，再最小实现。保留现有ID缺口/未来数据/迟到改写/计算期限测试。

## Task 2 — 共享连接证据

core/liquidity_service.rs添加可选API根字段与纯证据结构。runtime FeedObserver新增只读连接快照，LiquidityWatchHandle保留同一观察器克隆，service latest_snapshot注入证据；不新增连接、REST请求或另起观测线程。infra/path_structure_sources.rs解码可选字段。缺少新字段不认为正常连接。更新现有literal fixtures为None，协议读取向后兼容。

## Task 3 — research判定与呈现

fixed_joint_oos.rs 删除两处 execution_grade 门禁；保留快照/符号/ID/接收时间/截止验收。连接不可用时拒绝当前未冻结窗口，重连/source run变化不恢复旧窗口。第二级价格年龄统一为3000ms，仅正常连接且连续ID数据可沿用价格。T0和结算仍保留原严格2秒年龄，单独衡量。显式RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW与已拒绝原因，纯显示模块不计算新概率。

## Task 4 — 启动与目录

脚本默认输出改 fixed_joint_future_oos_v2，研究readiness只检查所需成交流连接与快照，而非depth/bookTicker。已有不兼容源报明缺少元数据，不能隐式杀别人的服务。失联/陈旧持续失败仍退出。Python测试覆盖execution_grade=false但成交流ready可启动、旧源不兼容、失败/清理/复用。保留原v1目录。

## Task 5 — 验证

研究lib、runtime lib、来源decoder测试、架构边界、脚本配置/生命周期测试、fmt/diff、workspace all-targets check；构建最新runtime与research release，validate-only核验原模型SHA不变。当前用户进程不停止/启动；最终给重启指令及新目录说明。不自动提交、合并、推送。

## 已验证（2026-09-17）

- RED：盘口 false 未产生预测、第三个静默秒被拒绝、未知连接未被拒绝，均在修复前得到失败断言；额外复现迟到拒绝被同次恢复状态覆盖的问题。
- GREEN：research lib 115、runtime lib 732、core lib 68、架构164、HTTP来源4及启动器生命周期5项通过；配置脚本、workspace all-targets check、fmt和diff校验通过。
- 实际原始证据：aggTrade3453581700/1701及底层trade8087877229/7230连续，成交相隔2462ms；成交到本机接收163/162ms。该段支持短暂无成交，不支持本机漏包解释，不据此断言其他时间全无问题。
- 未进行生产启停、提交、推送或冻结模型重训；workspace全量慢速归档测试未运行。本轮是研究输入验收修复，不是模型发布门禁通过。
