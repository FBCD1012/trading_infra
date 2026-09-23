# Shock OOS 自动质量门禁验证记录

日期：2026-09-23

分支：`codex/automatic-quality-gate`

范围：五条行情流质量门禁、派生样本暂停/恢复、样本质量台账、CLI 状态呈现，以及常驻质量监督器。未启动真实行情采集，未替换主目录正式二进制。

## 已验证合同

- `depth`、`aggTrade`、`bookTicker`、`futures`、`liquidation` 五条传输必须同时健康；OI 只作为诊断项，不阻断联合样本。
- 任一必需流降级时立即停止冻结新事件，宽限期后停止联合 OOS 进程；Liquidity 与 Raw Tape 继续运行。
- 恢复后必须连续稳定 30 秒才重新接收事件，并清空跨断点因果缓存。
- 进程重启前遗留的未结算样本被标记为 `SUPERVISOR_QUALITY_INTERRUPTED`，不会在恢复后补成完整样本。
- 样本质量按 `QUALIFIED_JOINT`、`TRADE_BASELINE_ONLY`、`QUARANTINED` 追加记录；不删除或改写原始证据。
- Binance REST 418 冷却截止时间优先于本地重试退避。
- 监督器为单一常驻进程，接入统一 Observability；退出后启动器会停止派生 OOS 并自动重启监督器。
- CLI 显示有效、待结算、隔离和成交旁路的真实计数，不再把固定 `1000` 写成训练完成度。

## 验证结果

### 格式与静态检查

- `cargo fmt --all -- --check`：通过。
- `git diff --check`：通过。
- `bash -n scripts/start_shock_candidate_oos_live.sh scripts/lib/shock_oos_supervisor.sh`：通过。
- `cargo check --workspace --all-targets`：通过。

### 聚焦测试

- Supervisor 状态机：7/7 通过。
- 样本质量台账：2/2 通过。
- Shock OOS 库与 CLI：12/12、5/5 通过。
- 启动脚本架构合同：1/1 通过。
- Runtime 五流健康 HTTP 合同：6/6 通过。首次在受限沙箱中因 loopback bind 权限失败，授权本地 loopback 后全部通过，确认不是代码失败。
- Observability 架构门禁：统一初始化和直接控制台输出两项均通过。

### 全量回归

- `cargo test --workspace`：通过；无失败。仓库既有的显式 ignored 压测、联网测试和大型历史研究测试保持 ignored。

### Release 构建

以下正式二进制均成功构建：

- `trading_system`
- `binance_rest_gateway`
- `shock_candidate_oos`
- `shock_oos_health_probe`
- `replay_failed_retest_v6`

## 未执行项

- 未进行真实 Binance 行情故障注入或正式采集启动，因为本次验证不应影响用户当前网络连接、REST 预算或主目录采集状态。
- 合并主分支后仍建议进行一次受控验收：正常采集 → 人工断开单流 → 确认 OOS 暂停而 Raw Tape 继续 → 恢复并等待 30 秒 → 确认只接收恢复后的新事件。
