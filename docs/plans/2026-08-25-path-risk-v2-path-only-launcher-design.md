# Path Risk V2 独立启动器设计

## 目标

`scripts/start_path_risk_v2_live_oos.sh` 必须只启动 Path Risk V2 Future OOS，不再隐式启动研究监督器、Liquidity、Polymarket 或策略 Runtime。

## 设计

- 启动器继续负责解析 Path Risk 模型、特征带、结算带、输出目录和轮询间隔参数。
- 启动器直接调用 `scripts/start_ten_minute_path_risk_v2_future_oos.sh`。
- 启动器不再检查 Liquidity HTTP health，也不再调用 `scripts/start_research_supervised.sh`。
- 特征带或结算带尚未产生时打印明确警告；下层 OOS 保留既有输入校验行为，启动器不得因此启动任何生产者。
- `Ctrl-C` 只停止由该脚本启动的 OOS 子进程。
- 如需启动数据生产者，由用户单独运行相应 Runtime/Liquidity 命令。

## 兼容性

保留 `--binary`、`--candidate-dir`、`--feature-tape`、`--settlement-tape`、`--output-dir` 和 `--interval-sec`。删除已经失去作用的 `--config`、`--bind` 与 `--startup-timeout-sec`，避免命令表面接受但实际忽略这些参数。

模型计算、CSV/JSON schema、输出目录默认值和 OOS 生命周期保持不变。

## 验证

- 静态测试确认启动器不包含研究监督器、Liquidity health 和后台所有权逻辑。
- 使用伪 OOS 子脚本验证缺少数据带时仅警告且不会拉起其他进程。
- 运行脚本语法检查及 Path Risk 启动器聚焦测试。
