# Range-depth clock evidence repair

User-approved conservative repair: preserve depth facts and both original clocks, keep model admission unchanged, expose each phase's rejection. No clock adjustment, gate relaxation, model replacement, collector restart, sample rewrite, merge or push. Continue in the existing dirty feature checkout because the affected integration is uncommitted there; preserve all unrelated work.

## Evidence

Prediction `fixed-joint-oos:BTCUSDT:1791216600000` (2026-10-06 00:20 Shanghai settlement) contains partial M0 depth and null M2/M3 depth. M2/M3 API depth ages are 42/58 ms and sequence flags are continuous.

Bounded read-only inspection of complete, checksum-verified Raw Tape frames below the captured consumer checkpoint found:

| Phase | Ingress sequence | Depth update ID | Local receipt ms | Exchange E ms | E minus receipt |
| --- | ---: | ---: | ---: | ---: | ---: |
| M2 | 7536344 | 11741330643447 | 1791216719852 | 1791216719862 | +10 ms |
| M3 | 7536932 | 11741336311673 | 1791216779823 | 1791216779840 | +17 ms |

`RangeDepthV1::from_book` returns `None` whenever receipt < exchange E. This comparison suppresses the entire factual depth object rather than preserving evidence for the separate model clock gate. Neither sign nor magnitude alone identifies which clock is offset.

## Implementation and tests

1. Add failing core and real ordered-worker/publication regressions for positive exchange-minus-receipt offsets. Reject negative timestamps, malformed books and invalid certificates as before. Preserve raw timestamps and partial coverage flags exactly.
2. Remove only the cross-machine ordering prerequisite from factual range-depth construction. Keep the live range model's clock, cutoff, freshness, coverage and lineage checks unchanged. Prove that ahead-clock facts remain ineligible and future local receipts cannot enter a frozen phase.
3. Diagnose all three saved `phase_audit` entries independently, without modifying sealed predictions or their recovery identity. Expose diagnostics in Trace, report and the existing five-line CLI; preserve legacy records with no audit evidence. Add failing CLI regressions before implementation.
4. Run focused core/runtime/research tests, affected regression suites, workspace all-target check and architecture checks. Review the patch and build the affected release binaries. Do not restart the live processes.

The 200 bps source-coverage limitation is a separate unresolved issue. This repair must not certify missing depth or make the frozen expert eligible by changing its gates.

## 修复与验收结果（2026-10-06）

- 已删除事实构造层对两个机器时钟先后顺序的错误前提；仍拒绝负时间戳、非法盘口和非法证书。`ObservableDepthV1` 未改。
- 用上述 10/17 ms 时间差先复现 core 构造和真实有序分析线程发布丢失深度，再验证修复。测试保留原始时间、数值、序列连续标记和不完整覆盖标记。
- 模型 `validate/project_range_depth` 准入不变：保留下来的超前交易所时间仍触发 `RANGE_DEPTH_CLOCK`，不完整范围仍触发 `RANGE_DEPTH_PARTIAL`。没有重训、调概率或补造完整深度。
- 从已封存的 `phase_audit` 独立诊断 M0/M2/M3；新增 Trace `phase_diagnostics`、报告 `range_phase_rejections` 和 `latest_range_phase_diagnostics`。旧预测的封存内容及概率不改写，无旧证据时不伪造成功。
- CLI 保持五行，原因行在首个拒绝之外展示不同的后续阶段原因，例如 `深度不完整｜M2/M3深度字段缺失｜沿用原联合`。

### 验证

| 检查 | 结果 |
| --- | --- |
| Core range-depth | 6 通过；新增回归先红后绿 |
| Runtime 全部库测试 | 828 通过、7 忽略、0 失败；新增工作线程回归先红后绿 |
| Research 全部库测试 | 338 通过、3 忽略、0 失败 |
| 实际冻结产物的完整采集/结算/重启、动态路由/回退 | 显式运行 2 项默认忽略测试，均通过 |
| Range adapter / parity / wall replay | 分别 10 / 4 / 27 通过 |
| 动态联合集成测试 | 2 项要求指定产物的测试保持默认忽略；上述实际产物库测试已单独运行 |
| 启动器与紧凑终端 | 5 项启动回归 + 1 项 PTY 回归通过；目录迁移断言先红后绿 |
| `cargo check --workspace --all-targets -j2` | 通过 |
| 两个生产者/OOS release 二进制 | 编译通过（3m43s）；新 OOS 二进制 `--validate-only` 冻结模型校验通过，未开启采集 |
| 本次改动 Rust 文件格式、`git diff --check` | 通过 |
| 全仓格式检查 | 未通过：既有模块顺序及其他未涉及文件格式差异；未批量改写 |
| 架构检查 | 166 通过、2 项既有失败：historical_dynamic_enhancement 未注册统一观测、直接终端输出 382 次超过旧基线 |

进程型启动测试首次受沙箱禁止 `ps` 影响，给予进程列表访问权限后通过。未把权限失败解释为业务故障。未执行完整 `cargo test --workspace`，不声称全仓测试全部通过。

独立只读审查未发现本次补丁的 P1/P2 阻断项。模型文件 SHA-256 保持 `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`。

本轮 release 二进制 SHA-256：

- `target/release/trading_system`：`bab333725691ab2bcae2f8d97e8e317b0ebbfe268b7eb8b871b7421e3b1b1d8f`
- `target/release/fixed_joint_probability_oos`：`e425e1547443e13546c5cdab20a123615f0c819071e5da5fb5701b66cbbc3037`

离线产物验证 Trace 独立保存在 `/private/tmp/range-depth-release.PFz7pj/trace`，未打开实际 OOS 输出账本或行情连接。

### 启用边界

`recorder.rs/live_range_depth.rs` 参与 OOS 程序身份计算，因此下次 V3 启动默认改为 `logs/v3_full_dynamic_future_oos_v3`，保留 v1/v2 目录；显式 `FIXED_JOINT_OUTPUT_DIR` 覆盖仍有效，但旧身份目录会继续被保护性拒绝。默认新目录的计数从新证据开始，并非删除历史样本。

本轮不重启现有采集或 OOS。事实源和 OOS 都需在下次启用新版后才会应用修复；复用仍运行的旧事实源不能验证此修复。历史 null 不从后见数据回填。200 bps 双侧范围完整性仍未解决，也未声称实盘增强已生效。
