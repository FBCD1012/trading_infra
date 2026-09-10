# Binance REST Gateway Design

## Goal

让多个实时研究模块共享一个 Binance Futures REST 请求管理层，高频成交/深度数据优先通过 WebSocket 获取，避免各模块独立重试导致 429/418，并保证 Path Structure 的断档恢复不会被低优先级请求抢占。

## Scope

第一期只覆盖 Binance Futures REST。现有 WebSocket 采集协议保留；本设计不改变交易所事实字段、不伪造跨交易所成交、不放宽 Path Structure 的质量门。

## Architecture

所有进程通过本机 `127.0.0.1` REST Gateway 请求 Binance。Gateway 维护共享请求预算、请求去重、短 TTL 缓存、优先级队列和全局熔断状态。实时进程继续从交易 WebSocket 消费 aggTrade、depth、bookTicker；REST 只负责启动快照、低频 OI/K线、断档补采和深度重同步。

请求优先级固定为：AggTrade 断档恢复、Depth 重同步、当前价格必要快照、OI/Funding、K线与历史研究。相同请求在 Gateway 内合并；429/418 进入全局 cooldown，读取 `Retry-After`，cooldown 内拒绝新的低优先级请求。网关状态提供请求数、缓存命中、排队、拒绝和熔断剩余时间，供运行健康检查使用。

## Failure and Causality Rules

- WebSocket 是高频主事实源；REST 不参与正常逐笔轮询。
- AggTrade 断档必须按 aggregate trade ID 补采；不同交易所数据只能作为独立特征，不能填充 Binance ID 序列。
- 418/429 的退避状态跨所有本机客户端共享，不能由单个模块独立重试。
- 未恢复的 Path 窗口保持 `PENDING_RECOVERY`，在明确的恢复截止时间前不永久结算；超过截止时间才标记不可训练，并保留原因。
- 所有时间戳、source age、序列连续性和 execution-grade 检查继续 fail-closed。

## Initial Components

1. 修复并锁定 `PathStructureLiquidityClient` 的 execution-grade 检查，恢复隔离分支基线测试。
2. 在 `trading-infra` 增加可注入时钟/传输的 REST gateway 核心：配额、缓存键、优先级、cooldown、Retry-After 和请求合并。
3. 将 `BinanceRestClient` 的 Futures 请求改为 gateway-backed；保留现有返回类型和调用者协议。
4. 增加本机网关服务与启动/健康检查入口；总控脚本负责拥有或复用它，不影响 WebSocket 上游。
5. 将 Liquidity driver 的 aggTrade、depth resync、OI 和 ticker fallback 接入优先级请求；禁止独立 retry loop 绕过 gateway。
6. 增加 Path pending-recovery 结算状态和运行指标，确保短暂 REST 失败不再制造不可恢复的边界缺失。

## Verification

验证必须覆盖：429/418 全局熔断、Retry-After、请求去重、TTL 缓存、优先级、公平退避、进程重启后的状态恢复、WebSocket 继续运行、AggTrade 按 ID 补采、Path pending recovery、execution-grade 拒绝、总控启动/停止/故障清理。所有新行为先写失败测试，再实现；完成前运行受影响 crate 测试、网关集成测试、脚本语法检查和完整 workspace 检查。

## Non-goals

本期不实现跨机器共享限流、不把 Binance REST 变成高频行情通道、不调整交易策略、不将隐藏状态直接解释为做市商身份或意图。
