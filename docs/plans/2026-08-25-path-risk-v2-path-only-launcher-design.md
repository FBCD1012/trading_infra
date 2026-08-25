# Path Risk V2 独立启动器设计

## 目标

`scripts/start_path_risk_v2_live_oos.sh` 必须启动完整但最小的 Path Risk V2 数据管道：仅包含提供特征与结算带所必需的 Liquidity 服务和 Future OOS，不得启动研究监督器、Polymarket 或策略 Runtime。

## 设计

- 启动器继续负责解析 Path Risk 模型、特征带、结算带、输出目录和轮询间隔参数。
- 启动器直接运行 `trading_system liquidity-serve`，由它生成 Path Risk V2 特征带与结算带，然后调用 `scripts/start_ten_minute_path_risk_v2_future_oos.sh`。
- 启动器检查 Liquidity HTTP health；若已有服务则复用，否则只启动最小 Liquidity 服务。
- 启动器永远不调用 `scripts/start_research_supervised.sh` 或 `scripts/start_services.sh`，因此不会启动 Polymarket 和策略 Runtime。
- `Ctrl-C` 停止由该脚本拥有的 OOS 和最小特征生产器，但不停止复用的外部 Liquidity 服务。

## 兼容性

保留 OOS 参数，并新增/恢复 `--config`、`--bind`、`--liquidity-binary`、`--liquidity-interval-ms` 与 `--startup-timeout-sec`，这些参数只控制最小 Liquidity 特征生产器。

模型计算、CSV/JSON schema、输出目录默认值和 OOS 生命周期保持不变。

## 验证

- 静态测试确认启动器直接包含最小 `liquidity-serve` 和 OOS，同时不包含研究监督器、完整服务脚本、Polymarket或主策略命令。
- 运行脚本语法检查及 Path Risk 启动器聚焦测试。
