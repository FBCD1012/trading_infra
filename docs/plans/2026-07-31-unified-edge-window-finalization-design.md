# 统一 Edge 窗口收口设计

## 问题

当前运行时同时存在两个互不相干的 Edge 触发器：

- `scripts/test_alpha_strategies.sh` 观察 Alpha CSV 行数。启动后的第一次轮询会把已有 CSV
  视为“新增数据”，立即执行 `alpha-context-edge`。
- `scripts/watch_microstructure_edge.sh` 按预先登记的两小时窗口采集，在窗口结束并等待
  600 秒结算后执行报告任务。

因此终端一边显示 `[edge][waiting]`，另一边却立即写出 Alpha Edge。这里不是结算等待失效，
而是独立的 Alpha CSV 触发器绕过了窗口状态规划。`recent-hours` 又以 CSV 最新一行为基准，
不能证明样本属于本轮研究。

## 已批准方案

只保留一个研究窗口收口事实源：`scripts/watch_microstructure_edge.sh`。

每轮状态固定为：

1. 在下一个十分钟网格登记两小时窗口 `[window_start, window_end)`。
2. 窗口开始后只采集，不运行 Alpha Edge。
3. 窗口结束后将不可变报告任务写入队列。
4. 报告任务仅在 `window_end + 600s` 后可领取。
5. 同一任务同时收口盘口、Alpha 和其他研究报告。
6. Alpha 只读取 `sample_time` 位于本轮半开区间的已结算记录。
7. Alpha 没有任何满足独立样本门槛的组合时，打印“本轮无 Edge”，不写 Edge JSON。

## 身份与边界

- 调度身份：`generation_id + window_start + window_end`。
- `generation_id` 使用启动会话 ID，并写入 Alpha 报告元数据。
- 窗口使用半开区间 `[window_start, window_end)`，防止相邻窗口重复计入边界事件。
- Alpha 的 `sample_time` 是信号时间。等待 600 秒后，本轮最后一个信号才具备结算机会。
- 启动器不再创建 Alpha 实时轮询子进程；`test_alpha_strategies.sh` 只保留手动研究用途。
- 该改动是研究状态引擎和报告边界调整，不改变 Alpha 规则、打分、方向或 Live/Paper 行为。

## 输出语义

Edge 文件表示“本轮存在至少一个达到门槛的 Alpha×盘口组合”，不再表示“分析器运行过”。

- 有合格组合：写入并压缩
  `alpha_context_edge_{window_start}_{window_end}.json.gz`。
- 无合格组合：不产生 Edge 文件；已完成队列任务本身作为窗口收口审计。
- 分析失败、CSV 损坏或数据服务不可用：报告任务失败，不伪装成“无 Edge”。

## Rust 接口

`alpha-context-edge` 增加精确窗口参数：

- `--window-start-ms`
- `--window-end-ms`
- `--generation-id`
- `--finalized-at-ms`
- `--skip-empty-output`

窗口参数必须成对出现，且结束时间大于开始时间。报告 JSON 保存窗口身份与收口时间。
`--recent-hours` 继续支持手动探索，但统一收口任务只使用精确窗口，不使用相对时间。

## 验证

- 启动器测试证明不再启动 `test_alpha_strategies.sh`，且不存在 Alpha watcher PID。
- watcher 测试证明 Alpha 报告只在 `run_report_job()` 中执行，并传入精确窗口和
  `--skip-empty-output`。
- Rust 单元测试证明窗口为半开区间。
- CLI 测试证明窗口参数和元数据参数可解析。
- 命令级测试证明空报告不会写文件。
- 运行脚本语法测试、聚焦 Rust 测试、格式检查和完整测试。
