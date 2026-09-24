# Market Tape 跨重启顺序恢复设计

## 问题

Market Tape 进程每次启动都把活动分区 epoch 初始化为 1，但关闭分区按包含 epoch 的文件名排序。多次重启并轮转后，同一流会存在多个 `segment-000001`；文件名顺序不再等于 `ingress_sequence` 顺序，启动扫描会把较新的分区放在较旧分区前面，触发严格递增门禁。

## 设计

关闭分区的唯一事实顺序由分区内第一条数据记录的 `ingress_sequence` 决定，而不是文件名。启动时先校验每个关闭分区并提取首尾 sequence、最大 connection generation 和接收时间，再按首 sequence 排序；相邻分区必须严格连续递增，重叠或倒退仍然失败关闭。

活动分区 epoch 从所有已关闭分区文件名中的最大 epoch 加一恢复，后续重启不再重复使用已存在的 epoch。现有重复 epoch 文件无需重命名或删除，兼容扫描器会按真实 sequence 正确恢复。

## 验证

新增多次重启、多次轮转回归测试，明确制造重复 epoch 文件名并验证：重启成功、sequence 连续、历史记录按序重放、新分区 epoch 大于既有最大值。保留 checksum、feed、symbol、严格递增和 checkpoint 门禁。
