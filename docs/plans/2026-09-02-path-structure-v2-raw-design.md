# Path Structure V2 RAW 设计

## 目标

采集与任何预测模型独立的十分钟真实路径事实，供未来定价、Path Risk、流动性墙及其他模型按窗口离线联合训练。

## 时间与数据边界

- 每个整十分钟窗口在 T0 冻结首个合格成交价为 strike。
- 从 T0 起逐秒记录价格、相对 strike 距离、主动买卖金额、成交数量和数据质量。
- 在 T0+600秒固定结算路径类别、最大上下 excursion、首次触达、穿越、收回和终点方向。
- 只读取 Liquidity 的成交事实；不读取 M2、M3、Path Risk、联合概率或任何模型 artifact。
- Wall V2 继续由同一 Liquidity 进程独立采集，使用时间和 run/config identity 在离线阶段对齐，不写入 V2 RAW 标签。

## 协议与兼容

新增 `ten_minute_path_structure_raw.v2` 及独立 `ten_minute_path_structure_raw_future_oos_v2` 目录。V1 文件和读取器保留，只读归档，不再作为推荐采集入口。V2 event id 只由 symbol、window start 和协议版本决定，不含模型或阶段。

## 运行

一键入口只拥有 Liquidity（同时落墙事实）和 Path Structure V2 RAW。启动门禁要求盘口 execution-grade；随后从下一个完整 T0 开始，禁止补录错过的窗口。Ctrl-C 回收全部自有进程。
