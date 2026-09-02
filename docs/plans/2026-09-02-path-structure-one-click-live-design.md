# Path Structure 一键启动设计

## 目标

提供一个命令启动 Path Structure 所需的最小实时链路：Liquidity、Path Risk V2 RAW OOS 和 Path Structure V1。不得启动定价、联合概率、Alpha 或交易任务。

## 生命周期

总控脚本在后台启动现有 `start_path_risk_v2_raw_oos.sh`，轮询 Liquidity 健康接口与 Path Risk 状态文件；两者就绪后，在前台启动现有 `start_ten_minute_path_structure_oos.sh`。任一子进程异常退出时，总控脚本返回失败。收到 `INT`、`TERM` 或 `HUP` 时，复用 `scripts/lib/process_tree.sh` 有界停止整个子进程树并回收锁。

## 边界

- 保留两个现有脚本的单用途语义。
- 新脚本只负责组合和生命周期，不复制采集算法。
- 支持显式覆盖配置、二进制、输出目录、端口和预热超时。
- 默认使用 `/Users/dongqing/trading_system` 作为运行数据根目录。

## 验收

- 静态测试确认只引用三个目标入口，不引用定价、联合概率或 Alpha 启动器。
- 模拟上游健康后确认 Path Structure 被启动。
- 模拟上游失败和终端信号时确认子进程被回收。
- Shell 语法、现有单用途启动器测试和相关 Rust 测试通过。
