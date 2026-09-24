# Market Tape Restart Ordering Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** 修复 Market Tape 多次重启后关闭分区文件名顺序与真实 ingress sequence 顺序不一致导致的启动失败。

**Architecture:** 启动恢复按关闭分区文件名中持久化的 durable sequence 排序，读取后校验文件名 sequence 与实际内容一致，再执行全局严格递增校验；活动 epoch 从已归档最大 epoch 续号。现有 Raw Tape 文件保持不可变。

**Tech Stack:** Rust、Tokio、gzip、SHA-256、Cargo integration tests。

---

### Task 1: 复现跨重启排序故障

**Files:**
- Modify: `crates/trading-infra/tests/market_tape.rs`

1. 写入多次启动、轮转并产生重复 epoch 文件名的集成测试。
2. 运行该测试，确认因 `closed market tape ingress sequence is not strictly increasing` 失败。

### Task 2: 按真实 sequence 恢复关闭分区

**Files:**
- Modify: `crates/trading-infra/src/market_tape.rs`

1. 为关闭分区扫描结果增加最大 epoch，并解析文件名中的 durable sequence。
2. 每个分区独立完成 checksum、协议、feed、symbol 和内部顺序校验。
3. 按 durable sequence 和关闭时间排序分区，再做文件名一致性与跨分区严格递增校验。
4. 从已关闭分区最大 epoch 加一初始化活动 epoch。
5. 运行新增测试，确认通过。

### Task 3: 回归与真实归档只读验证

**Files:**
- Test: `crates/trading-infra/tests/market_tape.rs`

1. 运行 Market Tape 全部单元与集成测试。
2. 运行格式化和 `trading-infra` 编译检查。
3. 使用现有 `artifacts/market_tape_v1` 的只读副本验证 11M+ bookTicker 归档可成功恢复，绝不改写正式数据。
4. 检查 diff，并提交修复分支。
