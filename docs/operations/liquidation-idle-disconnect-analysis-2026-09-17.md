# 清算流一分钟断开诊断（2026-09-17）

## 结论边界

在完全不运行 Rust 行情、科学计算及写盘模块的独立客户端中，复现了约一分钟 TLS 非正常关闭。结合连续两次行情测试中的规律，当前首要假设是空闲连接被代理/上游链路某一环节关闭，而本机客户端只被动回复服务端 Ping，未提供主动保活。

这说明本次故障不依赖行情计算或写盘代码即可发生，不应继续直接归因为计算阻塞。但尚未识别关闭连接的具体节点，也没有证明修改生产心跳后长期故障完全消失。

## 原有代码与历史证据

- 清算读取超时配置 600000ms；本次报错为 TLS Unexpected EOF，不是本机 idle timeout 分支。
- `trading-infra/src/binance_ws.rs` 清算订阅循环会将收到的 Ping 原载荷作为 Pong 发回，没有定时主动 Ping。
- `trading-infra/src/websocket_transport.rs` 使用本机 HTTP CONNECT 代理 127.0.0.1:7897；设置 TCP_NODELAY，未在此处显式配置 socket TCP keepalive。CONNECT 请求中的 Keep-Alive 字样不是定时 WebSocket 心跳。
- 前两轮五分钟测试清算连接存活时间（毫秒）：89889、59815、59773、59713；59498、89846、59782、59925。六次接近 60 秒，两次接近 90 秒，符合空闲周期重置的可疑模式，但缺少逐控制帧时间，不能直接得出每次距最后帧正好一分钟。
- 只读查询代理控制接口：keep-alive-idle=0、keep-alive-interval=0、disable-keep-alive=false。没有获得明确的一分钟空闲超时配置；不能将 0 解读成所有链路均关闭保活。

## 两分钟轻量对照

临时目录 `/private/tmp/liquidation-idle-ab-240a6eay`。两个并行公共清算连接使用同一地址 `wss://fstream.binance.com/market/stream?streams=btcusdt@forceOrder`，同一本机代理，控制接口观测路线指纹相同。无 REST、模型或正式采集；无重连重试；仅接收公开数据和发送协议控制帧。

| 客户端 | 结果 | 控制帧与实际数据 |
| --- | --- | --- |
| 原样：只回复服务端 Ping | 59.785 秒 SSLEOFError，错误为 UNEXPECTED_EOF_WHILE_READING | 收到服务端 Ping 0、清算事件 0 |
| 每 20 秒主动 Ping，并正常回复服务端 Ping | 跑满 120 秒，主动结束 | 主动 Ping 5、匹配 Pong 5、服务端 Ping 1（已回复）、清算事件 6 |

两条连接均 TLSv1.3，Python/OpenSSL 客户端复现与 Rust/rustls 客户端相同类别错误，进一步缩小了业务代码及 TLS 库特有问题的解释空间。测试工具正常退出，两个测试 socket 已关闭，未修改生产代码或代理配置。

限制：只有一对连接、两分钟，服务端 Ping 到达存在差异，后半段有真实清算数据；路线相同不保证远端后端实例相同。结果明显支持主动保活方案，但不是控制所有变量、锁定关闭节点或长期稳定性的证明。

## 下一步应处理的层级

在公共 WebSocket 传输层验证可配置主动心跳，而非更改模型、降低数据门禁、增加 REST 轮询或把 EOF 当作无事发生。保留被动 Pong，识别匹配 Pong 并测量 RTT，以独立超时判定连接无响应；写盘或业务 channel 满时不能让控制帧处理无界等待。部署前需要重复对照与较长静默测试、控制帧压力及退出测试。

观测须分别记录最后控制帧、最后业务事件、Ping/Pong 和连接中断区间。心跳或重连不能更新清算事实时间，也不能声称补齐断开期间数据。恢复连接与恢复业务数据是不同状态。

协议依据：[Binance USD-M 连接规则](https://developers.binance.com/en/docs/products/derivatives-trading-usds-futures/websocket-market-streams/Connect)、[Rustls Unexpected EOF](https://docs.rs/rustls/latest/rustls/manual/_03_howto/index.html#unexpected-eof)、[RFC 6455 Ping/Pong](https://datatracker.ietf.org/doc/html/rfc6455#section-5.5.2)。

原始证据：[对照报告](/private/tmp/liquidation-idle-ab-240a6eay/report.json)。

## 公共传输层修复

Binance futures、depth、aggTrade、bookTicker、liquidation 五条订阅统一使用独立的 Tokio socket owner。原始连接接口继续保留，其他提供商可显式使用该 owner，不改变其应用级心跳。

| 设置 | 默认值 | 环境变量 |
| --- | --- | --- |
| 主动 Ping 间隔 | 20 秒 | `TRADING_WS_HEARTBEAT_INTERVAL_MS` |
| 匹配 Pong 超时 | 10 秒 | `TRADING_WS_PONG_TIMEOUT_MS` |
| 控制帧写超时 | 3 秒 | `TRADING_WS_CONTROL_WRITE_TIMEOUT_MS` |
| 接收队列容量 | 1024 帧 | `TRADING_WS_MESSAGE_QUEUE_CAPACITY` |

控制帧处理不等待业务 channel。只有载荷匹配的 Pong 确认待处理 Ping；业务消息或无关 Pong 不替代确认。接收时间在 owner 读到业务帧时记录。队列溢出终止当前连接代际并明确报告错误，不静默丢帧后继续运行；正常 Close 则保留并排空已经接收的业务帧。订阅取消后中止 owner。

既有 FeedObserver 记录 `feed.heartbeat.ping_sent`、`feed.heartbeat.pong_received`（`rtt_us`）、服务端 Ping 回复及心跳超时。队列溢出、控制帧写超时、空闲超时使用独立事件与 typed error 分类。所有事件复用 feed/session/run/symbol 上下文，心跳不更新业务事实的新鲜度，不触发数据恢复。

### 自动化验证

- 公共 owner 单元测试 19 项通过，覆盖匹配与无关 Pong、业务背压、队列溢出、写超时、公平调度、取消退出、原始错误链和正常关闭排空。
- 本机真实 WebSocket peer 集成测试 2 项通过：原清算订阅无主动 Ping 的失败回归修复，及五条公开订阅均使用心跳 owner。
- FeedObserver 持久化集成测试通过，验证实际传输 hook 的 Pong/RTT 关联身份；typed transport 分类回归通过。
- workspace library tests、all-targets check、168 项架构测试、格式与 diff 检查通过；Release runtime 编译通过。

上述自动化检查不代表真实上游长期稳定性。实际行情测试使用显式 opt-in 的 `live_liquidation_heartbeat_trace_smoke`，单独连接公开清算 WS 120 秒，不启动正式采集、REST 网关、模型或交易。

### 修复后实际 Rust 行情验证

隔离目录 `/private/tmp/rust-liquidation-heartbeat-0Pc0Ze`：测试通过，总测试耗时 120.61 秒，连接后的观测时长约 120 秒。无提前断线、无心跳超时，收到 1 条真实清算事件。主动 Ping 6 次、匹配 Pong 5 次；第 6 次 Ping 在测试终止边界发送，随后主动取消订阅，未等待其回复，不能记作超时或失配。

五次实测 RTT 分别为 152.584、393.044、185.964、115.211、127.906ms。RTT 是本机主动 Ping 到对应 Pong 的往返时间，不是清算业务消息的单程延迟。最后事件为 `feed.stopped`；writer 状态 STOPPED、队列为 0、DEBUG/TRACE 与关键事件丢弃均为 0、无写入或压缩错误，压缩归档已生成。

此次验证直接使用修改后的 Rust 订阅及真实传输 hook，跨过此前约 60 秒的故障点，但仅为一次短测，尚不能证明长时运行完全无断线或确定原关闭节点。未启动正式采集或交易。Release runtime 的 SHA256 为 `67b6527c2bbd48914945af10d382cb6f8b635dcf4314a95f7ebd5605937cadc2`；已有进程不会热替换，须重启相应上游进程才会使用新代码。

原始证据：[Rust 验证报告](/private/tmp/rust-liquidation-heartbeat-0Pc0Ze/report.json)。
