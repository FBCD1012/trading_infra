# 最新 RAW 训练路径模型：独立实时推理

## 启动

本机已构建 `target/release/raw_path_live` 后：

```bash
cd /Users/dongqing/trading_system && \
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_raw_path_model_live.sh
```

首次在其他 checkout 使用，需要分别构建所在 package 的二进制，不能只用根 package 的 `--bin`：

```bash
cargo build --release -p trading-research --bin raw_path_live
cargo build --release -p trading-infra --bin binance_rest_gateway
cargo build --release -p trading_system --bin trading_system
```

脚本自动校验模型、复用本机共享 REST 网关和兼容的新鲜 Liquidity，必要时只启动最小行情源。已有共享进程不会被替换或停止。一次 Ctrl-C 清理本次拥有的推理进程及行情源；网关沿用现有共享预算与生命周期。

可用 `--bind 127.0.0.1:8788` 选择已经运行的对应行情源，或用 `--liquidity-binary PATH` 指定经过验证的行情二进制。`--inference-binary PATH` 指定独立推理程序；`--collector-binary` 仅是该选项的兼容别名，**不会启动 RAW 采集器**。

默认模型：`artifacts/research_runs/raw_path_rust_v1_20260917_02/model.json`。

## 输出含义

- 从启动后的下一个完整 T0 开始积累在线特征，不补算启动前窗口。
- 第120秒输出到第600秒的上冲/下探 P50、P80、P95；第180秒再输出一次，各自相对该阶段的价格。
- 每个秒点等待1秒迟到宽限，超过2秒处理时限则拒绝该窗口；末笔成交价格最大允许年龄为3秒。这些规则复用现有联合 OOS 的因果时钟，不是放宽行情门禁。
- 第一次输出时间是“下个完整十分钟边界＋2分钟＋约1秒”，不是固定10–20分钟的波动率预热。
- 没有 M2/M3、联合概率、盘口特征、自动交易、重新训练或旧 RAW 冻结/结算计数。
- 分位数预测剩余最大幅度，不预测终点方向。P95是模型的名义分位数，不表示已经达到95%实际覆盖。当前模型未通过正式发布门禁，始终研究用途、`actionable:false`。

## 持久化与诊断

默认独立目录 `logs/raw_path_model_live_v1/`：

- `manifest.json`：协议、模型 SHA、首个构建身份；同目录拒绝切换模型。
- `predictions.jsonl`：每个阶段一条不可改写预测，包含时钟、特征、源身份、模型/构建/会话/进程身份以及量化输出。
- `latest.json`：最后一条已持久化预测。**恢复进程不将旧预测作为新预测显示**；读取时必须检查其中目标时间及旁边的状态，不能把文件存在当作新鲜预测。
- `status.json`：状态变化及正常停止时更新；这是状态变更记录，不是逐次抓取行情的 heartbeat。
- `runtime.lock`：现有 ownership-aware 可恢复进程锁，禁止手工删除存活进程的锁。

后台 Trace 使用现有 `logs/observability/`，启动器明确关闭 Trace 终端输出。不修改原始训练记录，也不把推理日志用作模型标签。断流、生产者切换、成交 ID 缺口、冻结秒点后迟到成交和处理超时均拒绝当前前缀；已输出阶段预测保持不变。持久化失败立即退出，不伪装为网络重连。

单独组件调试（需要预先启动兼容 Liquidity）：

```bash
target/release/raw_path_live \
  --artifact artifacts/research_runs/raw_path_rust_v1_20260917_02/model.json \
  --output-dir logs/raw_path_model_live_v1 \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot
```

## 本次验证（2026-09-18）

- 独立推理专项：13项通过；本机 artifact 回归另行显式执行，684组保存分位数均在 `1e-10` 误差内一致。
- Research library：115项通过；架构边界：168项通过（单独编译该纯文件检查测试，不替换主运行时二进制）。
- 本地假行情启动器契约：9项通过，包含共享进程保护、失败与信号清理、模型绑定和失败观测。
- 新 release 二进制构建、真实模型 `--validate-only`、workspace all-targets check、workspace fmt、脚本语法及 diff 空白检查均验证。
- 二进制 SHA256：`0fbcac037ab42483b2057c4cc10bf58425f53e352e8edd904e285848e6d90496`。
- 模型 SHA256：`517c992d547a58b7ed97082244b180e4a1bc440c5f247302abe512abb5a607bb`。
- 原 `target/release/trading_system` SHA 保持 `75f87dec1e6ab618dcf63a78dcb4dc2f2b529e25f1c7271f86194a8142c28302`，未替换或推广诊断构建。

以上是离线数值和本地生命周期验证，不是已运行真实市场 Future OOS，也不是全 workspace 测试全量通过声明。本次未启动/停止正式行情或采集进程，未修改模型文件、旧 RAW 状态及其他已有工作区改动；未提交、合并或推送。
