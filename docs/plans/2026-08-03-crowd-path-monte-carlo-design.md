# Crowd Path Monte Carlo 设计

## 目标

在现有隔离的 Crowd Entry 十分钟研究模块内，继续使用蒙特卡洛模拟疑似散户开仓区间，但不预设“散户必错”。每一条模拟路径回答：

1. 当前到固定十分钟结算前，主要开仓区是否被触达；
2. 触达后，冻结方向的订单流是否真正激活；
3. 激活后是顺势延续、吸收后直接反向、触及不利流动性区后反向，还是反向机制未明；
4. 固定十分钟边界最终是 UP 还是 DOWN。

模块只生成研究概率与人工建议，不自动下单，不接入 Polymarket，不修改 Alpha、Paper、Live 或其他概率管道。

## 方案比较

### 方案一：继续只模拟终点

现有模拟只统计十分钟终点和累计订单流，无法区分“直接吸收反向”和“先触及流动性区再反向”，不采用。

### 方案二：模拟结束后套静态反向分数

这种方案不能保证各类概率互斥和守恒，也会丢失路径顺序，不采用。

### 方案三：路径内状态跟踪（采用）

每条蒙特卡洛路径内部记录开仓区触达、方向激活、不利流动性区触达、收回和最终结算。所有概率直接来自路径计数。

## 路径几何

开仓区使用已冻结主候选的 ZoneBand，不在模拟中重新选区。

预计不利流动性区：

- LONG：选择主区域下方最近的结构候选区；
- SHORT：选择主区域上方最近的结构候选区；
- 如果不存在相邻结构候选，将主区域按完整宽度向不利方向平移一个区域作为透明回退。

这个区域不声称必然包含真实止损或机构订单。

## 单条路径状态规划

    WAITING_FOR_ZONE
    → ZONE_TOUCHED
    → PRIMARY_FLOW_ACTIVE
    → FOLLOW / ABSORB_REVERSE / SWEEP_REVERSE / DIRECT_OPPOSITE
    → FIXED_10M_SETTLEMENT

状态只存在于一次模拟路径内部。合同层仍然首次就绪后冻结一次，后续真实行情只记录路径。

区域触达：一步价格区间与主开仓区相交即触达；初始价格位于区域内时在第零步触达。

方向激活：只统计触达后的主动买卖量。累计净订单流占总订单流至少 5%，并与冻结方向一致时激活。首次激活后方向冻结。

## 互斥路径分类

分类只针对已触达主区域并激活冻结方向的路径。

1. FOLLOW：固定结算方向与散户方向一致。
2. SWEEP_REVERSE：结算方向相反，并且路径触及预计不利流动性区。是否收回主区域另行记录，不再作为 sweep 的必要条件。
3. ABSORB_REVERSE：结算方向相反、没有触及不利区，同时满足同向订单流保持占优、有利位移不超过主区域半宽，以及冻结快照显示高吸收或对手方深度补充。
4. DIRECT_OPPOSITE：结算方向相反，但不满足 sweep 或 absorption 的解释条件。
5. UNRESOLVED：没有触达、没有形成冻结方向订单流或没有形成有效方向。

分类优先级固定为 SWEEP_REVERSE → ABSORB_REVERSE → DIRECT_OPPOSITE → FOLLOW/UNRESOLVED，防止重复计数。

## 两组概率

当前无条件概率以所有有效路径为分母：

- p_entry_zone_touch
- p_primary_activation
- p_follow
- p_absorb_reverse
- p_sweep_reverse
- p_direct_opposite
- p_unresolved

五种最终路径类别之和必须等于 1。

区域触达且方向激活后的条件概率：

- p_follow_given_activation
- p_absorb_reverse_given_activation
- p_sweep_reverse_given_activation
- p_direct_opposite_given_activation
- p_reclaim_given_sweep

前四项必须等于 1。条件路径不足时保持 None，不生成 50/50 占位值。

## 蒙特卡洛动力学

第一版保留已验证的经验成交量抽样、订单流冲击、盘口深度、吸收、韧性、OI 持续性和收益残差模拟，只增加路径状态。不在样本不足时引入 Hawkes、拟合参数或虚构“机构行为”。

未来数据足够后，可以在不改变输出契约的前提下替换为分块重采样或拟合到达过程。

## 决策建议

建议只使用条件概率，并受无条件触达/激活概率约束：

- FOLLOW：顺势条件概率达到阈值且激活概率足够；
- ABSORB_REVERSE：吸收直反条件概率达到阈值；
- SWEEP_REVERSE：扫流动性反向条件概率达到阈值；
- OPPOSITE：总反向占优，但单一机制不足；
- OBSERVE：区域不易触达、激活不足、机制冲突或输入未校准。

建议只供手动研究，不自动开仓。

## 数据隔离

现有文件保持不变：

- monte_carlo_probabilities_v1.csv
- monte_carlo_settlements_v1.csv

新增：

- crowd_path_probabilities_v1.csv
- crowd_path_settlements_v1.csv

旧文件不迁移、不覆盖。新概率按 contract_id 幂等写一次，新结算按 settlement_id 幂等写一次。

## 固定十分钟结算

继续使用本轮 window open 作为 UP/DOWN 基准。利用现有结算 high/low、对应时间和结算价记录：

- 实际是否触达主开仓区；
- 实际是否触达预计不利流动性区；
- 触达不利区后，结算价是否已收回主区域；
- 实际结算方向是否与散户方向一致。

公开行情不能证明真实吸收者身份。因此结算记录可观测事实，不把直接反向强行命名为“机构吸收”。预测吸收概率保留给未来统计验证。

## 兼容与失败策略

- 路径估计作为可选、带版本的嵌套结构附着在冻结蒙特卡洛结果上；
- 旧未完成结算载荷缺少该结构时仍能反序列化，只写旧结算；
- 输入未就绪时不登记合同；
- 概率不守恒、区域无效或目标时间非法仍是结构错误；
- 行情短时不足只返回 NOT_READY，不得终止进程。

## 验证

- 纯分类测试覆盖 LONG/SHORT 的 follow、absorb、sweep、direct opposite 和 unresolved；
- 守恒测试覆盖无条件和条件分母；
- 确定性测试保证相同合同、输入和 seed 输出一致；
- 冻结测试保证同一十分钟只构建一次；
- CSV 测试保证新旧文件隔离、幂等和表头迁移；
- 结算测试覆盖触达、不利区触达、收回和同向/反向；
- 进程测试确认独立命令与第一次 Ctrl-C 退出；
- 最后执行格式检查、完整测试和 release 构建。

