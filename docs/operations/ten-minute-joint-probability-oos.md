# 十分钟联合概率 Future OOS

该记录器评估冻结的 M2/M3 + PathRisk 联合概率候选，只用于研究，不产生交易指令。

## 推荐：一键联合概率看板

下面一条命令会启动或复用完整上游，但终端只显示联合概率、结算和累计质量。M2/M3、PathRisk、Liquidity 和 joint-shadow 的生命周期写入后台日志。

```bash
cd /Users/dongqing/trading_system/.worktrees/ten-minute-joint-shadow-v1
bash scripts/start_ten_minute_joint_probability_live.sh
```

后台日志：`/Users/dongqing/trading_system/logs/ten_minute_joint_probability_upstream.log`。

Ctrl-C 会停止本看板及其本次启动的上游进程；启动前已经存在并被复用的服务不会被关闭。

## 仅启动 OOS 读取器

如果上游已经由其他终端管理，可以只运行 OOS 读取器。它只读取已有的 `joint_shadow_state_v1.json`，不会启动或重启任何上游服务。

```bash
cd /Users/dongqing/trading_system/.worktrees/ten-minute-joint-shadow-v1
bash scripts/start_ten_minute_joint_probability_oos.sh
```

显式路径版本：

```bash
bash scripts/start_ten_minute_joint_probability_oos.sh \
  --binary /Users/dongqing/trading_system/.worktrees/ten-minute-joint-shadow-v1/target/release/ten_minute_joint_probability_oos \
  --artifact /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_joint_probability_v1_20260831_r1/joint_probability_artifact_v1.json \
  --joint-shadow-dir /Users/dongqing/trading_system/logs/ten_minute_joint_shadow_v1 \
  --output-dir /Users/dongqing/trading_system/logs/ten_minute_joint_probability_future_oos_v1
```

## 准入规则

- 只读取状态为 `Complete`、没有缺失或陈旧原因的联合事件。
- 不回填已经结算的历史窗口；首次启动时只允许尚未结算的当前窗口，随后只接收 OOS 启动后新出现的窗口。
- 训练截止时间及以前的窗口不生成概率。
- 冻结联合模型哈希和 joint-shadow 上游身份；任一身份变化时拒绝继续写入原目录。
- joint-shadow 超过 30 秒未更新时显示“等待上游”，不使用旧数据计算概率。

## 输出

- `joint_probability_oos_predictions_v1.csv`：预测时立即写入，不含未来结算信息。
- `joint_probability_oos_settlements_v1.csv`：结算到达后独立追加实际方向、HIT/MISS、Brier 和 Log Loss。
- `joint_probability_oos_state_v1.json`：可恢复生命周期状态。
- `joint_probability_oos_report_v1.json`：累计概率质量。

当前历史训练 artifact 没有内嵌实时基座模型身份，因此报告保留 `live_base_identity_not_embedded_in_historical_artifact` 阻断项。OOS 仍可用于测量当前实际组合，但不能把历史留出成绩直接当作这组实时基座的已验证成绩。
