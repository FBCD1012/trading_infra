# 五条行情流 Raw Tape V1

`market_raw_frame.v1` 是 Liquidity 的耐久摄取边界，覆盖 futures、depth、aggTrade、bookTicker 与 liquidation。启用后，WebSocket 原始 Text/Binary 帧先进入每条流独立的 writer；只有包含该帧的批次完成 `sync_data` 后，reader 才把它交给解析与业务状态。Raw Tape 不改变 Wall、模型、门禁或交易逻辑。

## 数据合同

每个 `data` 记录保存 feed、symbol、本地 ingress sequence、连接代际、接收时间、来源、原始 payload、长度及 SHA-256。控制记录包括 `generation_started`、`external_gap`、`recovery` 与 `generation_ended`。bookTicker 的 update ID 不承担连续性语义；Depth 与 aggTrade 继续使用交易所业务 ID 做各自的连续性检查。

每条流公开三根游标：

```text
received_sequence → durable_sequence → consumed_sequence
```

收到不等于可用；只有 `durable_sequence` 推进后业务 reader 才可见。重启时从持久 checkpoint 重放，稳定 identity 用于去重。连接代际变化会通知 Runtime 作废跨缺口归因。

## 写入与故障策略

- 默认以 5ms、256 帧或 1MiB 中任一条件提交批次。
- 每流未提交内存预算 64MiB，单帧上限 8MiB，最老未提交年龄 1 秒。
- byte budget、writer 队列、`sync_data` 或归档超时均失败关闭对应 feed；不得把未提交帧发布给业务层。
- 活动段按 1 小时或 256MiB 轮转。关闭段校验后 gzip，并以 manifest 原子发布。
- 启动只截断不完整尾帧；完整帧 checksum 错误直接停止该流。
- 关闭分区 manifest 保存已校验的尾序号、控制记录连接代际、最后数据帧连接代际、最后接收时间和分区 epoch。正常重启只读取轻量 manifest 与完整活动段，不再解压重放已经消费的全部历史归档。旧 manifest 启动时只做 manifest、文件名和压缩长度的结构校验；其内容 checksum 在真正需要重放该分区时按原路径校验，无法恢复的数据代际以新的高位代际明确切断跨重启归因。
- Reader 使用启动恢复时冻结的 sequence 与“最后已提交数据帧之后”偏移作为一致性恢复游标；writer 即使先提交新帧也不会把 reader 跳到新帧之后，数据帧之后尚未消费的 gap/generation 控制记录也会保留。
- 只删除超过 7 天且有可验证 manifest 的关闭段。40GiB 预算或 15GiB 最低可用磁盘不能满足时失败关闭，不提前删除未过期事实。

公共 WebSocket owner 每处理 64 个连续就绪业务帧主动让出调度，Ping、Pong、Close 与超时检查仍由 socket owner 管理。该公平性修复不依赖放大原有 1024 接收队列。

## 恢复语义

- Depth：缺口立即作废盘口与撤补单归因；REST 快照先写入 Tape，再与已提交 delta 桥接。
- aggTrade：按成交 ID 发现缺口；REST 回补以 `rest_recovery` 写入同一 Tape 后去重消费。
- bookTicker：REST 只恢复当前 BBO，记录为 `rest_state_recovery`；跨代际不延续 Wall 生命周期归因。
- futures：闭合 K 线 REST seed 逐条写入 Tape 后再合并；盘中更新仍按 WebSocket 代际审计。
- liquidation：无可靠补发；缺口永久保留，新连接只接收未来事件。

## 运行与观测

默认配置位于 `config.yaml` 的 `market_tape`。健康快照和 Trace 包含三根游标、帧数/时间 lag、writer 队列字节与高水位、未提交年龄、提交耗时、同步错误、缺口/恢复/重复/解析拒绝、活动段、压缩积压和磁盘保护状态。

正常退出顺序是停止 socket、写入 `generation_ended`、同步尾批次、reader 追到 durable cursor、保存 checkpoint、关闭 writer；总排空上限 30 秒，超时返回非零。

本模块只保证“本机已收到帧”的耐久性。Binance 到本机之前的公网或代理丢包仍须通过业务 sequence、代际与显式 gap 审计，不能宣称物理零损失。

## 2026-09-23 验收证据

修复后的 journal 路径完成两轮隔离真实行情运行（约 17 分钟与 15 分钟），中间使用同一 Tape 根目录重启。最终消费 checkpoint 为 futures 6,164、depth 24,130、aggTrade 35,657、bookTicker 817,594、liquidation 28。两轮均为 `feed.transport.queue_overflow=0`、`market.tape.failed=0`、`market.tape.commit_slow=0`。两次 Ctrl-C 排空约 0.12 秒与 0.11 秒，退出码均为零；退出合同要求所有已打开 reader 追平 durable sequence。

重启成功扫描既有活动段。bookTicker 两次跨过 256MiB 分区门槛；两份关闭段均可完整 gzip 解压，manifest 中的 gzip SHA-256、解压 raw SHA-256 与解压长度全部匹配。五流显式压力测试还通过了每流 100,000 帧、合计 500,000 帧的顺序与三游标一致性验证。

真实测试期间，共享 Binance REST 状态处于 HTTP 418 冷却。WebSocket 原始帧（包括 depth delta）已耐久落盘，但 REST depth 快照、闭合 K 线 seed 与 OI 刷新不可用。因此这份证据验证的是耐久摄取、重放、轮转、背压与关闭；不能据此声称该外部条件下的 Depth 快照桥接或 execution-grade Wall 语义已通过。
