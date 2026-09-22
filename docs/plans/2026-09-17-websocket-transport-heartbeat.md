# Public WebSocket Heartbeat Implementation Plan

**Goal:** 修复当前清算流约一分钟空闲断开所暴露的主动保活缺口，不修改模型、事实协议或数据门禁。

**Architecture:** 在 trading-infra 公共传输层增加有界、自主运行的 WebSocket 收流/控制帧 owner。保持既有原始连接接口兼容，Binance futures/depth/aggTrade/bookTicker/liquidation 五条行情订阅统一使用该 owner；其他服务可显式复用，不强行修改其应用级心跳协议。通过已有连接 hook 传输控制帧观测到 runtime 的已注册 feed context。

**Tech Stack:** Rust、Tokio、tokio-tungstenite、既有 Observability；不添加外部依赖。

用户已在诊断建议之后明确要求修公共传输层；采用主动心跳方案，而非 TCP 保活单独替代、模型修改或 REST 轮询。保留当前脏工作区；不提交、合并或推送。

## Task 1: 建立失败回归

Files: `crates/trading-infra/tests/websocket_heartbeat.rs`。

1. 使用本机实际 WebSocket peer 运行现有清算订阅。
2. 验证静默时 25 秒内主动 Ping；现有实现预期超时失败。
3. 关闭自有测试任务，不启动生产采集。

Run: `cargo test -p trading-infra --test websocket_heartbeat -- --nocapture`。

## Task 2: 公共传输 owner

Files: `crates/trading-infra/src/websocket_transport.rs`、新增 `websocket_transport/heartbeat.rs` 与测试。

1. 提供经验证的 typed settings；默认 Ping 20s、Pong timeout 10s、控制帧写超时 3s、有界消息队列 1024。
2. 可选环境覆盖均严格验证，不接受零值、无界容量或无效时间关系。
3. 只允许一个待确认 Ping；匹配 payload 才清除超时，业务数据和错误 Pong 不伪造确认。
4. socket owner 独立于业务 consumer；遇到队列满立即 fail closed，经单独终止通道报告错误，不阻塞读流或静默丢输入。
5. 携带 socket 收到业务帧时的真实接收时间，不用之后分发时间覆盖。
6. Drop 中止并回收 owner 生命周期；控制帧仅更新传输活动，不更新业务事实新鲜度。
7. 测试心跳、匹配/错误 Pong、服务端 Ping 回复、Pong timeout、消息泛洪、公平调度、消费者阻塞、队列溢出、写超时、取消退出与原始错误链保留。

## Task 3: 五流与观测接入

Files: `crates/trading-infra/src/binance_ws.rs`、`binance_depth.rs`、`crates/trading-runtime/src/liquidity_feed_observability.rs`、相关 tests。

1. 五个订阅切换公共 owner，保留解析、业务 channel 背压和公开函数签名。
2. 成交、报价与盘口保留 owner 收到业务帧时的 receive time；不让 Pong 成为业务消息。
3. hook 在 feed context 记录 heartbeat Ping/Pong/RTT 与 timeout/queue overflow，附上现有 session/run/feed/symbol。
4. 用 typed transport failure 做细粒度分类，保留现有 WebSocket/IO 原始错误链及旧分类。
5. 业务 channel 堵塞时仍需及时将传输失败传到订阅调用方，防止永久卡在 dispatch。

## Task 4: 验证与交付

1. focused infra/runtime tests 与本机 peer 端到端压力/取消测试。
2. workspace fmt/check、架构 tests、workspace library tests。
3. 如构建条件允许，使用实际修复后 Rust 清算订阅做隔离真实行情验证，不把原 Python 对照当作修复验证。
4. 更新运维说明与 fresh verification 证据；明确短测限制。生产采集仍关闭，新二进制须重启上游才生效。
