# 联合概率与 Wall V2 对齐采集设计

## 目标

在不改变当前联合概率模型、不改变终端显示、不启用交易的前提下，将 Wall V2 事实按同一十分钟事件、同一 M2/M3 观察时点写入联合研究数据。当前 `M2 + M3 + PathRisk` 联合模型继续作为冻结基线，待墙体样本充分后再比较全量重训与残差增强两个候选。

## 已确认约束

- CLI 继续只显示联合概率、窗口状态、结算对比和累计质量，不显示墙体字段。
- Liquidity Runtime 是 Binance depth、bookTicker、aggTrade 和 Wall V2 的唯一事实源。
- 联合研究链不得建立第二套 Binance 连接或第二套本地订单簿。
- Wall V2 缺失、陈旧、未预热、归因未完成或不可用时，基础联合概率继续输出；不得将缺失解释成“没有墙”。
- 当前联合 artifact、OOS 台账和指标保持不变，不用新增样本回写或调整现有模型。
- 不自动启用正式交易。

## 架构

```text
Binance depth / bookTicker / aggTrade
                  |
          Liquidity Runtime
          /               \
   PathRisk facts       Wall V2 facts
          \               /
           aligned joint collector
                  |
     M2 + M3 + PathRisk + Wall V2
                  |
       immutable aligned event ledger
```

Wall V2 在 Liquidity Runtime 内维护订单簿连续性、墙身份、成交归因和生命周期。联合采集器只读取带 observation ID、as-of 时间、配置哈希和质量状态的不可变快照，不重新解释原始盘口。

## 时间协议

每个十分钟事件保存四个明确时点：

- `T0`：窗口开始、结算线和事件身份。
- `T+2m`：M2、PathRisk M2、Wall V2 M2 快照。
- `T+3m`：M3、PathRisk M3、Wall V2 M3 快照。
- `T+10m`：固定结算价格和实际 UP/DOWN。

Wall 快照必须满足 as-of 因果性。迟于观察截止到达的墙体状态不得回填为当时可见事实，只能进入审计字段。

## 联合数据协议

新增版本化、只追加的墙体对齐字段，至少包括：

- 墙事实协议版本、run ID、配置哈希和 observation ID。
- depth、bookTicker、aggTrade 各自的新鲜度与序列连续性。
- 买卖侧最近确认墙的连续距离 BPS、相对名义金额和邻域倍数。
- `ConfirmedLiquidity`、`AbsorbingLiquidity`、`PossibleIceberg`、`SuspectedSpoof` 等结构化状态。
- 出现、接近、成交、补回、撤走等生命周期事实。
- M2 到 M3 的墙距离、规模和状态变化。
- `Unresolved`、`Unavailable`、预热中、归因未完成等缺失原因。

不保存 `spoof_score`、`absorption_score` 等人工综合分数。旧联合 schema 和读取器保持可读；新增数据使用新协议和独立输出目录，禁止与旧行混写。

## 运行与故障隔离

默认启动入口仍负责启动最小事实源、M2/M3、PathRisk、联合采集与联合概率 OOS，但 CLI 只渲染当前联合概率生命周期。

- Wall V2 不可用：写入明确缺失原因，基础联合概率照常运行。
- 持久化变慢：使用有界队列，不反向阻塞 100ms 盘口处理。
- 序列断裂或重连：Wall V2 输出 `Unavailable` 并重新预热，不生成撤墙证据。
- 联合对齐失败：拒绝该墙体快照，但不删除或修改基础联合事件。
- 磁盘保护触发：暂停新增 Wall V2 研究持久化并告警，不终止行情、基础预测或结算。

## 训练策略

积累数据阶段不修改当前模型。样本充分后同时训练：

1. 全量联合候选：`M2 + M3 + PathRisk + Wall V2` 从头拟合。
2. 残差增强候选：以冻结基础概率为 offset，仅学习 Wall V2 的增量 log-odds。

两者必须使用按事件分组、带 embargo 的严格时间外折。历史重建只算训练或回测，不能算 Future OOS。最终用完全相同的未来窗口比较 Brier、Log Loss、ECE、高置信错判和不同波动状态表现。增强候选未实质胜过基础模型时不得替换。

## CLI

CLI 保持现有简洁形式，例如：

```text
[窗口] 07:20:00→07:30:00 | 结算倒计时=06:55
[联合预测] DOWN 71.4% | RESEARCH ONLY · NO TRADE
[结果结算] 实际=DOWN | 联合=DOWN | HIT
[累计质量] 预测=... | 已结算=... | Brier=... | LogLoss=... | 胜率=...
```

Wall V2 事实只进入独立数据、健康诊断和研究报告，不进入主 CLI。

## 历史数据归档

新协议启用前冻结旧联合运行数据，归档操作必须：

- 停止并验证相关写入者已退出。
- 将目标目录移动到带 UTC 时间戳和协议说明的归档目录，不删除任何文件。
- 生成原路径、Git commit、模型身份、文件列表、字节数、时间范围和 SHA-256 清单。
- 校验归档后文件数量、总字节数和哈希与归档前一致。
- 新协议使用全新的输出目录，禁止继续写入旧归档。
- 旧读取器与历史审计能力继续保留。

归档目标范围在实施前需要明确，避免误移动仍被其他研究链消费的原始深度、PathRisk 或长期样本。

## 验收

- 同一事件的 M2/M3、PathRisk 和 Wall V2 observation 时间严格对齐且满足因果性。
- Wall V2 缺失不会改变基础联合概率，也不会阻塞窗口结算。
- CLI 黄金输出不出现任何墙体字段且格式保持一致。
- 新数据协议可稳定往返序列化，旧联合数据仍可读取。
- 归档可验证、可恢复，无数据删除和 schema 混写。
- 固定输入下当前联合概率浮点结果完全不变。
- 完成聚焦测试、启动脚本测试、workspace check/test 和至少 12 个窗口 dry-run。
