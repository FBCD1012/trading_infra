# 历史行情与联合模型回放底座

仅用于离线研究。不启动、停止或替换实时模型，不使用行情REST共享预算，不重建Wall或模拟交易撮合。

## 分层接口

- Core：`historical_market::HistoricalAggTrade`，保存聚合ID、底层成交ID范围、价格数量、交易所事件时间和主动方向；没有伪造接收时间。
- Infra：`historical_data::cached_daily_archive`、`visit_verified_csv`、`visit_agg_trades`。固定官方USD-M日归档URL，SHA256校验、默认离线缓存、可选下载、文件锁、有限重试和流式解压。现有5MB小文件读取接口不变。
- Research：`historical_joint_replay::run`及同名CLI。固定时钟、前缀特征、冻结模型推理、标签和逐窗口评分。
- Trace：生命周期，以及`history.archive_ingest`、`history.feature_inference`、`history.evaluate_persist`阶段。正常完成阶段走DEBUG，慢计算/拒绝按现有观测契约处理；后台JSONL可查询。

## 一条命令

从项目根目录运行；输出目录必须是新的。下面示例重用9月16日缓存，不访问网络。

```bash
cargo build --release -p trading-research --bin historical_joint_replay && \
TRADING_OBSERVABILITY_TERMINAL=0 target/release/historical_joint_replay \
  --cache artifacts/market_history/binance_vision_btcusdt \
  --start 2026-09-16 --end 2026-09-16 \
  --artifact logs/fixed_joint_future_oos_v2/frozen_model.json \
  --candidate artifacts/research_runs/interaction_only_candidate_20260918_01/model.json \
  --output-dir artifacts/research_runs/historical_joint_replay_manual_01
```

去掉`--candidate`只比较原模型；显式添加`--allow-download`才补缺失归档。只支持BTCUSDT联合回放，但Infra标准成交与缓存接口可复用于其他交易对研究。

## 资源与完整性

第一版每批最多7个UTC日，大范围需要分批；此版本不提供跨批汇总、断点续跑或自动调参。流式读取单行上限4096字节，aggTrades单文件展开预算1GB；下载ZIP上限256MB，每请求60秒超时、最多2次尝试。每文件缓存锁，加同缓存根的下载锁，将下载限制为串行。缓存半成品/错误SHA明确失败，不擅自覆盖。

日归档覆盖`[当天00:00,次日00:00)`。首个窗口可能缺少前日最后成交，拒绝而不是填价格；最后一个窗口的结算需次日边界成交，缺下一日归档时拒绝。前一日1m K线用于T0前波动率。窗口必须晚于所有冻结模型截止时间；候选必须绑定同一个原模型SHA。

秒级价格取最后事件时间`<=second`的成交；成交统计为`(second-1000,second]`。一条aggTrade算一次，最大成交额按该聚合记录price×quantity，不拆成底层ID数。复用Core的20维前缀特征。T0/结算交易时间距离上限2秒，预测前缀点上限3秒，不放宽原门禁。交易所事件时间到秒边界的年龄不代表网络延迟。

## 产物和研究边界

- `sources.json`：官方URL、日期、文件SHA、压缩大小。
- `predictions.jsonl`：阶段特征、路径输出、各版本概率、起始价、结算价、事件时间及标签。
- `report.json`：同窗口Loss/AUC/Brier/ECE、拒绝计数、模型/候选/回放代码SHA。

输入是公共归档的事件时间重建，不是原本在线可用性证明，不标成Future OOS。归档不含本机接收时间、连接状态、完整盘口墙生命周期或滑点费用。源ID连续只证明归档序列，不证明在线连接正常。结算不可用/平价剔除可能影响评分子集，必须同时看拒绝比例。

已查看历史段以及受实时结果启发的新候选均按探索性分析处理；不得据此自动发布模型。保留独立研究产物与线上模型。

## 因果滚动基线与浅树对照

归档原始窗口、滚动基线和融合对照分三步执行，避免把未来标签带入当时的基础概率：

```bash
target/release/historical_joint_replay \
  --cache artifacts/market_history/binance_vision_btcusdt \
  --start 2026-06-18 --end 2026-06-24 \
  --raw-dataset \
  --output-dir artifacts/research_runs/historical_raw_windows_20260618_24_01

target/release/historical_walkforward_oof \
  --input-dir artifacts/research_runs/historical_raw_windows_20260618_24_01 \
  --output-dir artifacts/research_runs/historical_research_oof_manual_01 \
  --predict-batch 240

target/release/historical_tree_fusion \
  --input-dir artifacts/research_runs/historical_research_oof_manual_01 \
  --output-dir artifacts/research_runs/historical_tree_fusion_manual_01
```

多个不重叠原始批次可重复传入`--input-dir`。滚动训练要求每条预测的`base_trained_through_ms + 600000 <= window_start_ms`；融合层固定为深度3、最小叶40、叶概率平滑的浅树，直接使用原始概率，不做logit变换。它同时生成仅含`p2/p3`的方向树和加入路径摘要的路径树，使用60%训练、20%选择、20%回看测试及十分钟隔离带。

这里的基线家族是`raw_joint_full20_research.v1`，不是线上冻结M2/M3；路径字段也是因果前缀摘要，不是最新已选择Path模型的输出。回看测试如果包含开发期间已经查看过的日期，不属于纯净留出；最终仍须等待新的真实Future OOS。
