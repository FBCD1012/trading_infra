# 特殊信号模型 Implementation Plan

**Goal:** Rust训练当前V6特殊成交、墙、组合研究模型，不改实时采集与既有模型。

**Architecture:** 复用原始V6快照、身份校验、事件分组切分和评分。独立特征协议使用受冲击侧/对侧关系与缺失指示；浅层加权单树避免bootstrap重复稀有事件。训练标签为节点后十分钟恢复方向，输出同时转换为UP概率。所有结果标为已探索数据开发验证。

**Tech Stack:** Rust、serde、现有WeightedNode、Observability、原子JSON。

## Tasks

1. `special_signal_models.rs`先写失败测试：null墙不满足近墙；标签不能进入特征；树叶支持与序列化；未来时间拒绝沿用原始loader测试。
2. 用当前checkpoint构建连续成交响应与墙关系特征，数值未知独立编码。禁止从五分钟样本补造十分钟特征。
3. `trade_wall_comparison.rs`增加独立special入口，原V1/V2默认不变；严格SETTLED_JOINT/QUALIFIED_JOINT筛选，等事件权重，purge完整事件，depth2/3在验证段选择。
4. 新研究二进制接Observability；输出冻结来源、三模型、评分、阶段评分、概率明细和训练期coverage。稀疏字段仅审计，不能以1条韧性样本构建信号。
5. focused tests先红后绿；fmt、Research库测试、workspace check与架构测试。运行一次当前V6开发训练，不调参追逐测试段。不启动实时采集或OOS，不自动合并、推送。

## Validation contract

本批数据已阅，不是独立Future OOS。固定十分钟标签和因果时钟；隔离历史653条、TRADE_ONLY、不可用、平价及未结算数据。浅层树概率为带伪计数的叶子频率，未独立校准。最终概率必须附训练身份与观察节点，未来线上接入另需授权。
