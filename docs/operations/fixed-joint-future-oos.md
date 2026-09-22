# 最新 RAW Path 交互联合模型：真实 Future OOS

固定 `fixed_direction_path_joint_vision_20260917_01/model.json` 内未校准 `interactive_path`，不重新训练，不采用被拒绝的校准器。它是带路径候选中 Loss/Brier 更优的研究候选，并非已证明优于所有基线。M2、M3、无路径融合在完全相同的窗口上作为对照。

## 启动

首次构建三个不同 package 的二进制，避免旧的 default package bin target 错误：

```bash
cd /Users/dongqing/trading_system && \
cargo build --release -p trading_system --bin trading_system && \
cargo build --release -p trading-infra --bin binance_rest_gateway && \
cargo build --release -p trading-research --bin fixed_joint_probability_oos && \
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_fixed_joint_probability_live.sh
```

后续二进制已构建时：

```bash
TRADING_RUNTIME_ROOT=/Users/dongqing/trading_system \
bash /Users/dongqing/trading_system/scripts/start_fixed_joint_probability_live.sh
```

脚本管理 Gateway/Liquidity 的就绪与监督，健康上游会复用。它不启动旧联合模型、旧 Path Risk、RAW 采集器或交易策略。Ctrl-C 只停止本次拥有的进程，既有 RAW 采集和被复用的上游不受影响。Trace 写后台，不启动 trace follow。

## 预热与时钟

不是模型需要重新学习十分钟。优先复用本机 Liquidity 已缓存分钟线：T0 附近必须有恰好十根闭合分钟线、无内部缺口、末根关闭于 T0−1ms，并有同一 snapshot 的 600 秒已实现波动率。按训练协议缩放 `max(.01, realized_600_bps * sqrt(600000/540000))`，冻结后不滚动替换。

缓存完整时只等启动之后的下一个完整十分钟 T0。120 秒保存首个阶段输入，180 秒保存第二阶段并计算联合概率。每秒留 1000ms 到达缓冲，冻结截止为该秒后 2000ms；正常联合决策发生于 T0+181–182 秒，记录真实计算完成时间，不假称 T0+180 秒已知。超过截止就拒绝，不延长等待后补预测。

旧 Liquidity 二进制没有 `closed_count_10m` 新字段时默认0，不误认为缓存完整。此时可安全使用 OOS 实际收到且 ID 连续的交易重建十根此前分钟收盘，通常需要10–20分钟。新版上游添加的是本机缓存数量元数据，不为 OOS 额外向 Binance REST 请求历史。不要为升级这个元数据擅自杀掉其他采集共享的旧上游。

两类 M0 来源逐条区分：`live_liquidity_closed_1m_cached` 与 `live_received_aggtrade_closed_1m_reconstructed`。都不声称是旧方向模型第一10秒采样的原始 online anchor。原联合训练使用官方分钟归档重建锚点；真实 OOS 用来检验该协议在实际接入中的表现。

## 数据与拒绝

V2 只验收冻结模型实际依赖的成交流，不再用全市场 `execution_grade`（包含 depth/bookTicker）淘汰价格/成交流研究窗口。盘口执行门禁本身保持原样，这不是降低实盘交易要求，也没有给模型添加盘口输入。

本机 snapshot 新增可选根字段 `agg_trade_transport`，复用同一 FeedObserver 的连接/断线/恢复证据。新 OOS 缺少该字段就明确拒绝；旧客户端仍兼容。冻结窗口绑定源进程 run 与连接开始时间，断线、重连或源重启不会恢复已拒绝窗口。当前输入恢复后终端提示等待下一窗口，历史拒绝原因保留在 report 和账本。

每秒价格点与 RAW 训练采集规则一致：最后成交年龄不超过3000ms、连接证据有效且已收到 ID 连续时，短暂无成交秒沿用最后成交价，成交量/笔数为零，不制造成交。socket 连接正常并不能证明数据绝无遗漏，仍保留迟到改写拒绝；超过3秒不能无限沿用。snapshot 新鲜度、冻结/计算截止、T0 与结算价格年龄仍为2000ms，三者不能混称“网络延迟”。

启动器以成交源的连接与数据新鲜度预热，不等待盘口执行资格；已有不兼容共享源不会被自动杀掉或替换，应由操作者手动重启最新行情二进制。

路径20维特征由 core 的纯前缀提取器计算，训练与在线共享同一计算，不要求未来601点。冻结120秒特征后不会用180秒时补到的成交修正。新成交若改动已冻结秒，记录 `LATE_TRADE_AFTER_SECOND_FREEZE` 并拒绝该窗口。

只接收本进程启动之后的新 T0；不能启动到一半再重建当前窗口。重启从预测/结算独立持久化账本恢复待结算预测，尚未产生预测的当前窗口保守丢弃，不回填。交易 ID 缺口、冲突、未来收到时间、陈旧输入、断流或错过冻结期限明确记入拒绝账本。

十分钟终点用已收到的最后一笔 event-time≤终点、年龄≤2000ms 的 BTCUSDT USD-M aggTrade 价格结算，留相同到达缓冲和截止。迟到/缺失结算标为不可用，平价单列，不混入二元指标。这个 UP/DOWN 标签不是订单执行、收益或交易结算。

## 输出

### 终端：只显示一个最终方向预测

不再分开显示 M2/M3 概率。第三分钟实际完成联合推断后，显示冻结的 `interactive_probability` 与其互补下跌概率、较大概率一侧的方向、窗口起始基准价、真实预测生成时间、固定结算终点和生成时剩余时间。50% 标为无倾向；无效概率标为不可用，不填50%。这里的“上涨/下跌”是窗口终点相对 T0 基准价，不承诺中途价格路径，也不是收益概率或交易指令。

交互终端每秒覆盖同一行结算倒计时，不重算或改写概率；重定向到文件时不写 ANSI/回车刷新，只记录变化与事件。恢复已有待结算预测时明确标记为恢复，不是假称新预测。结算展示预测方向、实际方向和命中/未命中；平价不计二元评分，缺失结果为不可评估，不能算失败。M2/M3 和路径特征仍完整留在账本中。

正常启动到一半时显示“等待下一完整十分钟窗口”，真正的断流/质量拒绝保留具体阻断代码。Trace 仍在后台，不混入概率卡片。只改显示不会改变冻结 artifact、采集 build 身份或既有账本；重新构建并手动重启后生效，不能在运行的进程里自动替换。

### 终端累计 OOS 指标

启动（包括恢复账本）和新增预测/结算后，直接读取当前目录 `report.json` 中的 `metrics.interactive_path` 展示有效结算窗口、待结算、平价、不可用结算及 Log Loss、AUC、Brier、10分箱 ECE。不是离线训练成绩，也不是重新训练：只累计真实未来结算后的评分。待结算、平价与缺失结果不进入二元评分；零有效样本时指标不可用，只有单一涨跌类别时 AUC 不可用，其余指标仍显示。显示层不重新计算指标，也不每250ms读取报告。

报告读取或模型/协议/评分样本身份校验失败时，显示“指标不可用”，后台 Trace 保存错误；不填0，不中断已有预测。方向概率卡片与每秒倒计时保持原样。

本次仅更新联合研究程序，已有行情与网关二进制无需为显示更新而重建：

```bash
cd /Users/dongqing/trading_system && \
CARGO_INCREMENTAL=0 cargo build --release -p trading-research --bin fixed_joint_probability_oos && \
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_fixed_joint_probability_live.sh
```

若已有联合 OOS 进程写入同一输出目录，先在其终端 Ctrl-C 正常退出再启动；不要删除活进程的 `runtime.lock`。如需复用其他本机行情端口，可在启动脚本后追加 `--bind 127.0.0.1:8788`（端口必须对应兼容且健康的 Liquidity 服务）。

默认 `/Users/dongqing/trading_system/logs/fixed_joint_future_oos_v2/`，协议 `fixed_joint_future_oos.v2`。原 V1 目录和账本不修改；门禁/build 改变后的样本不混入旧统计：

- `identity.json`：冻结原 artifact 哈希、接入 build SHA、版本与时钟策略。变更身份须用新目录。
- `frozen_model.json`：原完整 artifact 的逐字节副本，重启核验哈希。
- `phases.csv`：120/180阶段20维输入、source/receive/feature availability 时钟、交易 ID 范围。
- `predictions.csv`：先写入并 flush 的联合预测、M2/M3/无路径对照及路径证据；无未来标签。
- `settlements.csv`：独立追加未来结果，重启幂等。
- `rejections.csv`：窗口、分类原因、记录时间。
- `report.json`：同窗口 Loss/AUC/Brier/ECE、样本/待结算/平价/不可用数量和来源分布。没有可评分数据时指标为 null，不是假0。

使用 PID 锁防止同目录双写。持久化错误停止进程，不伪装成普通网络恢复。`future_oos=true` 表示前瞻验证流程；仍然 `actionable=false`、`release_ready=false`，不自动更新参数或晋级。
