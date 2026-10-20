# 成交、墙与联合模型：第一轮离线实验

## 结果

三个 Rust bagging CART 模型已经训练。主结果目录：`artifacts/trade_wall_models_v1_20261002_b/`。
每组16棵树，深度2/3/4仅按验证段Log Loss选择，最终均选择2；最小叶样本61。
没有校准，没有上线，没有更改当前采集或Future OOS。

| 模型 | 测试Log Loss | 测试AUC | 测试Brier |
| --- | ---: | ---: | ---: |
| 训练段常数先验 | 0.693490 | 0.500000 | 0.250171 |
| 成交基线 | 0.692048 | 0.523153 | 0.249454 |
| 仅墙 | 0.704969 | 0.513036 | 0.255117 |
| 成交＋墙 | 0.703016 | 0.517973 | 0.254199 |

没有证实墙的稳定增益。联合相对成交基线的Log Loss差值为+0.010968，
19个UTC小时块、1000次配对重采样的探索性95%区间为[-0.012979,+0.038000]，跨零。
小时块无法消除更长时间的市场依赖，这不是严格独立样本置信保证。
不能把本轮结果解释成墙无效，也不能据此挑测试子段继续调参。

## 数据与标签

- 输入仅为V6目录，不混入旧5分钟成交基线标签。
- 观察时间范围UTC：2026-09-25 05:01:03至2026-10-01 17:02:43。
- 目标：观察点之后600000ms的价格相对该观察价格上涨；平价不纳入二分类。
- 用质量决策及training_selection共同筛选，每事件取最早合格checkpoint。
- 共同事件4133；训练2469、验证822、测试827；切分边界处15条标签重叠被清除。
- 事件编号去重不等于统计独立；同段内仍存在时间和行情相关性。
- 所有三组使用同样训练、验证、测试记录，不把不同覆盖率误当作特征增益。
- 健康快照中没有墙编码为不存在；缺失/过期/质量异常快照不填成零。
- A有19个成交与价格响应特征；B有46个盘口与墙特征；C拼接两者。
- B不含主动流压力、攻击量、价格位移或不稳定的response_efficiency比值。
- 输出包括输入快照与SHA、模型与特征顺序、完整测试预测、排除计数和时间块评分。

## 墙特征覆盖限制

用dataset.json中target早于验证起点的2469条训练记录逐列检验，46个墙输入中14个为常数零：

- bid：absorbing_wall_count、iceberg_wall_count、suspected_spoof_count、
  retreat_elasticity_per_bps、wall_price_move_bps、moved_count_delta、
  refill_cycle_evidence_min、refill_resilience、refill_latency_known、refill_latency_ms。
- ask：iceberg_wall_count、suspected_spoof_count、wall_price_move_bps、moved_count_delta。

其中refill_latency_known为0表示延迟未知，数值列0只是带有缺失标记的占位。
常数字段本轮无法被树用于分裂；尚未证明其零值是市场少见状态还是上游采集/归因问题。
下一项有价值的审计是墙行为字段的记录覆盖与跨时间变化，不是根据本测试结果扩深树。

## 验证与复现

通过8项新增单元测试、Research库全部216项测试、workspace all-targets检查和格式检查。
没有运行workspace全量测试或部署候选。

```bash
cargo run -p trading-research --bin train_trade_wall_models -- \
  --input-dir artifacts/trade_wall_models_v1_20261002_b/sources \
  --output-dir artifacts/trade_wall_models_v1_reproduction_new
```

输出目录必须不存在。目录a是首轮结果；目录b仅增加不确定性计算，复用a的冻结输入，
没有改特征、模型参数或测试预测。生成文件不进入Git，训练代码和本说明可进入Git。
