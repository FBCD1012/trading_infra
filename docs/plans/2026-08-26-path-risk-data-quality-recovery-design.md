# Path Risk 实时数据质量恢复设计

## 背景与目标

Path Risk V2 的生产者与 OOS 循环仍在运行，但有效样本在 2026-08-26 07:40 CST 后停止稳定增长。审计发现两个独立的数据质量故障：

- 1 分钟 K 线断档后没有自动补种，导致 M0 剩余波动率不可计算，M2/M3 记录以 `missing_m0_remaining_volatility` 被拒绝。
- Compact Depth 在同一 UTC 小时内重启后，同时存在已发布分区和新增 staging。整点发布时触发 `immutable compact partition conflict`，错误路径持续泄漏临时 gzip 并阻塞后续小时。

修复目标是恢复有效样本增长、保留严格质量门禁、消除分区冲突与磁盘泄漏，并使行情链路故障可从健康接口直接定位。模型参数、概率算法、CSV/JSON schema 和发布门禁均不改变。

## 已确认根因

### Compact Depth

`DepthCompactArchiveWriter::shutdown` 会无条件发布当前活动小时。若进程在小时尚未结束时退出，该小时会被过早封存为不可变分区。同一小时重启后，新进程继续写入同小时 staging；进入下一小时时，新 staging 与已发布分区哈希不同，于是发布失败。

失败后 writer 恢复旧的 active partition。每个新秒再次尝试封存同一个旧小时，因此：

- 后续小时无法成为新的 active partition；
- 每秒产生一次发布失败与数据丢弃；
- `publish_staging` 在哈希冲突前已经生成临时 gzip，但冲突分支未清理临时文件。

现场证据为 25,936 个 `.tmp` 文件、约 7.6GB 临时数据，以及 24,000 次以上相同分区冲突。

### M0/K 线

Liquidity 的 K 线任务会重连 WebSocket，但 REST K 线 seed 仅在启动时执行一次。机器休眠、网络中断或代理重连产生分钟缺口后，depth、aggTrade 和 bookTicker 可以恢复，closed-candle buffer 却不会主动补齐缺口。Path Risk 在 M2/M3 时点从该 buffer 计算 M0，因有效历史不足而拒绝记录。

## 修复设计

### 1. Compact 分区生命周期

- 当前 UTC 小时始终视为开放分区，仅写 staging。
- 正常跨小时追加时，先封存上一小时，再打开新小时。
- 优雅退出仅封存已经闭合的小时；当前小时保留 durable staging，供下次启动继续写入。
- 相同 bucket 的重复记录只有逐字段完全一致才允许幂等合并；任何内容冲突都必须隔离并计数，不得静默覆盖。
- 发布过程使用临时文件清理守卫，成功、哈希冲突或其他错误均不遗留 `.tmp`。
- 单个历史小时冲突不能永久阻塞新小时。冲突 staging 被移动到恢复归档并记录 SLO，writer 随后允许处理新小时。

### 2. 现存冲突数据恢复

停机后对现有 final、manifest 与 staging 分别校验：

- final/manifest 必须通过现有哈希和 schema 校验；
- staging 必须通过 CSV schema、symbol、小时边界和时间顺序校验；
- 两者逐 bucket 合并，完全一致的重复项去重；内容冲突则保留双方并标记人工审计，不生成伪造的完整分区。

原始 final、manifest 和 staging 进入带时间戳的 `artifacts/runtime_resets/` 恢复目录。可重建的 `.compact-*.tmp` 在数量与路径审计后删除，不进入长期归档。删除后报告文件数、释放空间和不可恢复性。

### 3. K 线自动补种

- Liquidity 状态记录最后一个 closed candle 时间、分钟连续性和 REST seed 状态。
- 当最后 closed candle 超过允许年龄，或最近 10 分钟存在分钟缺口时，异步请求最近 `lookback.kline_1m` 根连续合约 1 分钟 K 线。
- 同一时间只允许一个补种请求；失败采用已有有界退避，不阻塞 depth、aggTrade、bookTicker 或 HTTP 服务。
- seed 与实时 candle 按 `close_time` 排序、去重并合并；只接受已关闭且因果时间不晚于当前时间的 K 线。
- Path Risk 仍然从同一 closed-candle 数学定义计算 M0。补种未完成或数据仍不连续时继续输出拒绝记录，不使用 aggTrade 波动率替代 M0。

### 4. 可观测性

Liquidity 健康响应增加：

- `last_closed_kline_age_ms`
- `closed_kline_gap_count_10m`
- `kline_seed_in_flight`
- `kline_seed_last_success_at`
- `kline_seed_last_error`

现有 feed readiness 字段保持兼容。Path Risk 看板继续显示原有拒绝原因，不把链路降级伪装成有效预测。

## 测试设计

测试必须先失败再实现：

1. 当前小时 graceful shutdown 后只留下 staging，不产生 final/manifest。
2. 同小时重启复用 staging，跨小时后生成一个可验证且包含全部秒的 final partition。
3. 发布冲突不会遗留临时文件，也不会阻塞下一个小时。
4. K 线缺口检测能识别陈旧尾部和内部分钟缺口。
5. 补种 seed 与实时 K 线合并后恢复连续历史且不覆盖较新的实时 candle。
6. 补种失败不阻塞其他 feed，并受单飞与退避控制。
7. Path Risk 在补种前保持 rejected，补种完成后使用原 M0 公式产出 accepted 记录。

完成后运行聚焦测试、workspace check/test、固定 Path Risk 回归，并执行最小实时 smoke test：观察至少两个 M2/M3 预测时点和一次跨小时封存。

## 非目标

- 不调整 Path Risk 模型、分位数校准或发布门禁。
- 不用 aggTrade realized volatility 替代 M0。
- 不改变 Compact Depth、Path Risk feature tape 或 settlement tape schema。
- 不自动启用交易。
