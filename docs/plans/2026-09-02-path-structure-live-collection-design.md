# Path Structure V1 实时采集设计

## 目标

在不训练、不替换现有 Path Risk V2 和联合概率 V1 的前提下，建立严格因果的十分钟路径结构实时样本。样本同时支持未来训练路径方向结构头，以及与 M2/M3 的公平联合训练。

## 核心原则

- 只记录启动后真实到达的数据，不进行历史补录或回填。
- M2 在窗口开始后 120 秒冻结，M3 在 180 秒冻结；两个阶段分别形成独立观察样本。
- 预测输入只包含冻结时刻可见事实；路径标签只在 T0+600 秒后生成。
- 当前 Path Risk V2 原始 P50/P80/P95、联合概率 V1 和现有 OOS 目录完全不变。
- 第一版不使用 Liquidity Wall V2，避免同时改变路径算法和墙特征。
- 所有协议、运行身份和输出目录独立，永久保持 `RESEARCH ONLY · NO TRADE`。

## 为什么这些数据足够

单独保存 `settled_up`、先触达和穿线结果，只能训练固定定义的分类器。为了让未来联合训练拥有可验证的增量信息，V1 同时保存三层证据：

1. 冻结特征：结算线距离、多周期收益/波动、成交方向与强度、当前 Path Risk 分位数。
2. 可重算轨迹：从冻结时刻到结算的 1 秒因果价格轨迹和对应数据质量。
3. 结算标签：由轨迹确定性派生的首次触达、穿线、收回、最大偏移、耗时和路径类别。

因此未来可以修改触达阈值或路径分类规则而不重新采集市场数据，也可以在相同事件上比较 M3、Path Structure 和联合模型。

## 数据流

```text
Liquidity API / Path Risk V2 state
              │
              ├── T0+120s 冻结 M2 特征
              ├── T0+180s 冻结 M3 特征
              │
              └── 每秒记录因果价格与成交摘要直到 T0+600s
                                      │
                                      ▼
                           确定性路径标签生成器
                                      │
                                      ▼
                observations.csv + trajectories.csv + settlements.csv
```

采集器读取受支持的 Liquidity 接口和现有 Path Risk V2 Future OOS 状态，不拥有、不重启这些上游。上游不新鲜、阶段截止已过或数据质量不足时明确跳过，不补录。

## 冻结输入

每个 M2/M3 观察保存：

- 窗口、阶段、观察时刻、目标结算时刻和结算线身份。
- 当前价格与相对结算线的有符号 BPS 距离。
- 10/30/60/120 秒收益、实现波动率和跳跃幅度。
- 主动买/卖名义金额、订单流不平衡、成交笔数、成交强度、连续同向成交和大单方向。
- 当前 Path Risk 上下 P50/P80/P95、预测尺度和波动状态。
- M2 到 M3 的价格、订单流、波动和路径分位数变化；M2 行中这些字段为空而不是伪造为零。
- 所有源身份、协议版本、as-of 时间、数据年龄、覆盖率、缺失原因和配置哈希。

## 可重算轨迹

每个有效观察从冻结时刻到 T0+600 秒，每秒最多写一行：

- 事件与阶段身份。
- 秒边界和事实 as-of 时间。
- last/mid/reference price、相对结算线 BPS。
- 该秒主动买卖名义金额、成交数和最大单笔金额。
- 源年龄、序列连续性和该秒是否有效。

不得前向填充跨越断流的价格。轨迹覆盖不足时保留原始事实并把结算状态标为不可评估。

## 结算标签

对 M2 和 M3 分别生成：

- `first_touch_side`: `upper/lower/tie/none`。
- `strike_crossed`、`strike_cross_count`。
- `cross_then_reclaim` 和最终收回方向。
- `max_upper_excursion_bps`、`max_lower_excursion_bps`。
- `time_to_upper_touch_ms`、`time_to_lower_touch_ms`、`time_to_strike_cross_ms`。
- `settled_up`、`flat`。
- `path_class`: `one_sided_up`、`one_sided_down`、`two_sided`、`spike_reclaim`、`no_cross`、`repeated_cross`。
- 轨迹覆盖率、最大数据间隙和标签是否可用于训练。

首次触达阈值不写死到原始轨迹中。结算文件保存本次标签策略和哈希，未来可由轨迹重算新标签版本。

## 协议与持久化

新增独立目录：

```text
logs/ten_minute_path_structure_future_oos_v1/
```

包含：

- `path_structure_identity_v1.json`
- `path_structure_state_v1.json`
- `path_structure_report_v1.json`
- `path_structure_observations_v1.csv`
- `path_structure_trajectories_v1.csv`
- `path_structure_settlements_v1.csv`

CSV 使用事件 ID 幂等写入，JSON 原子替换。身份绑定配置、源协议、Path Risk artifact、运行起点和标签策略。身份变化必须使用新目录。

## CLI

新增只负责本采集器的一键脚本，不启动交易 Runtime、联合概率或其他研究任务。终端只输出新生命周期事件：

```text
[结构冻结 M2] 距离=... | 订单流=... | Path P80=...
[结构冻结 M3] 距离=... | 订单流=... | Path P80=...
[结构结算] 阶段=M2 | 先触达=UP | 穿线=是 | 收回=否 | 最终=UP
[累计] 完整窗口=... | M2=... | M3=... | 不可评估=...
```

## 数据门槛

- 300 个完整窗口：第一次特征与标签探索，只能形成候选。
- 1,000 个完整窗口：允许进行严格时间折训练。
- 每个主要波动状态至少 100 个窗口。
- `spike_reclaim`、`two_sided`、`repeated_cross` 等稀有类别不足 100 个时，不训练独立类别头。
- Future OOS 覆盖率、缺失原因和理论窗口总数必须同时报告，禁止只报告完整样本指标。

## 验收

- M2/M3 冻结时间严格且无未来事实。
- 同一轨迹重放得到完全一致的标签。
- 断流、陈旧、阶段过期和结算缺失不会生成可训练标签。
- 重启不重复观察、轨迹或结算。
- 当前 Path Risk 和联合概率输出逐字节不变。
- 启动器只启动 Path Structure 采集器，并正确接管死亡锁、排空和退出。

## 实施状态（2026-09-02）

V1 已实现独立 Rust 采集器、因果冻结、逐秒轨迹、确定性标签、原子状态、幂等 CSV、覆盖报告与单用途启动脚本。运行前必须由操作者独立启动 Liquidity 和 Path Risk V2 RAW OOS；采集器不拥有这些上游的生命周期。流动性墙仍显式列入 `withheld_features`，本阶段没有训练或替换任何模型。
