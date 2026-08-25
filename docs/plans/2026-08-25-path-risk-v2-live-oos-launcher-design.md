# Path Risk V2 实时 OOS 一键启动脚本设计

## 目标

新增一个薄包装脚本，一条命令同时管理 Path Risk V2 的实时特征生产者和 Future OOS 评估器，避免只启动评估器后长期显示“等待首个实时特征”。不改变模型、数据协议、既有 OOS 身份或现有启动脚本语义。

## 入口与数据流

新入口为 `scripts/start_path_risk_v2_live_oos.sh`：

1. 解析配置、监听地址和 Path Risk OOS 参数。
2. 如果指定地址已有健康的 Liquidity 服务则复用；否则启动 `start_research_supervised.sh`。
3. 等待 `/v1/liquidity/health` 成功，确认实时特征生产者可用。
4. 前台运行 `start_ten_minute_path_risk_v2_future_oos.sh`，沿用现有冻结模型、Feature Tape、Settlement Tape 和输出目录。
5. 收到 Ctrl-C/TERM 时，停止自己启动的后台服务，并等待子进程退出；复用的外部服务不由包装脚本关闭。

## 失败处理

- 配置、二进制、候选目录或输入 Tape 缺失时，保留现有子脚本的失败关闭行为。
- Liquidity 在限定时间内未通过健康检查时，退出非零并清理本次启动的后台进程。
- OOS 子进程退出时，包装脚本透传退出码并清理后台进程。
- 不删除锁、状态、日志或研究资产。

## 验证

- Shell 语法检查。
- 静态契约测试确认：先启动/复用 Liquidity、等待健康检查、再启动 OOS，并拥有信号清理逻辑。
- 现有启动脚本测试保持通过。

