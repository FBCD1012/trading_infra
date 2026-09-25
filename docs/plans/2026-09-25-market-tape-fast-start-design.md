# Market Tape 快速冷启动设计

## 问题

`StreamState::open` 每次启动都会对每条流的全部关闭分区执行 gzip SHA-256、完整解压、原始 SHA-256 和逐帧解析。当前归档解压后约 20.9GiB，导致 Liquidity 在 HTTP 健康接口绑定前占满 CPU，超过启动器 180 秒门限。

## 方案

关闭分区 manifest 使用向后兼容的 V1 扩展，增加该分区结束时的 `last_sequence`、`last_generation`、`last_data_generation`、`last_received_at_ms` 和 `segment_epoch`。控制记录的最新代际与最后一条数据帧的代际分开保存，避免控制记录先进入下一代后掩盖真正的数据代际边界。这些字段来自归档前已经完成的逐帧校验，不改变原始 Tape 或帧协议。

启动时，新 manifest 只读取轻量元数据并校验 feed、symbol、文件名 durable sequence、gzip 文件长度和分区顺序。旧 manifest 缺少尾字段时只做相同的结构校验，真正重放时再执行完整 checksum 校验；活动文件仍执行完整逐帧 checksum 扫描与尾部截断。旧归档无法提供数据代际时，新连接使用高位恢复代际，明确禁止跨重启归因。

Reader 根据持久 checkpoint 跳过已经消费的关闭分区，并从 manifest 恢复最后连接代际；未消费分区仍按原有 checksum 路径读取。缺失 manifest、尾 manifest 不一致、活动帧损坏或 checkpoint 超前继续失败关闭。

Reader 的快速恢复使用启动时冻结的 sequence 与最后数据帧末尾偏移，不能在创建 reader 时分别读取正在变化的 sequence/offset。该偏移刻意保留数据帧之后的控制记录，确保 gap 与 generation 边界仍由下游观察到。

## 验证

- 多个关闭分区启动时不读取已消费的旧 gzip。
- 新版 manifest 恢复严格递增 sequence 和 generation。
- 旧 manifest 启动时不解压已消费归档，未消费分区在 reader 重放时完整校验。
- 损坏活动尾、manifest/文件名不一致和跨重启顺序仍失败关闭。
- 使用真实归档验证健康接口启动时间。
