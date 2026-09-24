# Market Tape 跨重启顺序恢复设计

## 问题

Market Tape 进程每次启动都把活动分区 epoch 初始化为 1，但关闭分区按包含 epoch 的文件名排序。多次重启并轮转后，同一流会存在多个 `segment-000001`；文件名顺序不再等于 `ingress_sequence` 顺序，启动扫描会把较新的分区放在较旧分区前面，触发严格递增门禁。

## 设计

关闭分区文件名末尾保存了分区关闭时已提交的 `durable_sequence`。启动时以这个持久化 sequence 为主排序键、关闭时间为同 sequence 分区的次排序键；随后读取并校验每个分区，要求文件名 sequence 与扫描后的实际 durable sequence 一致。相邻数据记录仍必须严格递增，重叠、倒退或文件名与内容不符都会失败关闭。

活动分区 epoch 从所有已关闭分区文件名中的最大 epoch 加一恢复，后续重启不再重复使用已存在的 epoch。现有重复 epoch 文件无需重命名或删除，兼容扫描器会按真实 sequence 正确恢复。

## 验证

新增多次重启、多次轮转回归测试，明确制造重复 epoch 文件名并验证：重启成功、sequence 连续、历史记录按序重放、新分区 epoch 大于既有最大值。保留 checksum、feed、symbol、严格递增和 checkpoint 门禁。
