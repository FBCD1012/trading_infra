# 候选识别隔离诊断：调度抢占证据

## 结论与边界

在不启动行情、归档、模型或业务共享锁的独立进程中，当前 release 库的原版候选识别函数仍出现百毫秒长尾。带资源计数的一轮捕获 **116.630ms 墙钟／1.119ms 同区间线程 CPU**；该计算前后非自愿上下文切换增加 **5**，轻/重缺页、主动上下文切换与块 I/O 计数均未增加。

这证实隔离计算确实经历了操作系统抢占，并排除了“必须由行情连接、业务共享锁、归档入队参与才能出现此类长尾”的说法。不能仅凭计数测出每次抢占的等待时长、抢占者或系统调度原因，也不能把该实验当作历史 476ms 或四次真实行情长尾的根因证明。分配器等系统内部机制没有被逐栈排除。

## 方法

- 唯一应用执行线程，合成上下两侧 3,402／3,451 个档位，预构建 topology；不重建 topology、不运行完整 Wall engine。
- 调用已编译的 `trading_runtime::liquidity_wall_v2::candidates::detect_wall_candidates`，上下两侧各一次。数据为合成测试数据，不是市场回放。
- 对齐 config.yaml 的参数：peer=50、minimum_peer=20、median_multiple=4、side_share=0.01、minimum_notional=100000、maximum_distance=50bps、cluster_gap_quantile=0.75。
- 计算区间使用现有 ComputeIntervalTimer，CPU 来自 CLOCK_THREAD_CPUTIME_ID；区间内不打印、不写文件、不连接网络、不主动 sleep 或注入锁阻塞。
- 资源计数通过 getrusage(RUSAGE_SELF) 在区间前后读取。计数是进程级而不是线程级；本隔离程序未创建其他应用线程。不能照搬该归因方式到多线程生产进程。
- 测量结果暂存在内存，循环结束后输出。循环持续计算，与真实行情帧间等待的负载形态不同；没有运行其他压力负载或修改优先级。
- 独立诊断源码及输出位于 `logs/diagnostics/task-wait-WTf746/`。未修改生产实现、模型、门禁或依赖，未重启正式采集。

## 结果

| 轮次 | 帧数 | P50 wall | P99 wall | 最大 wall／同帧 CPU | ≥100ms |
| --- | ---: | ---: | ---: | --- | ---: |
| 当前配置，20 秒，无资源计数 | 18,929 | 1.008ms | 1.766ms | 106.124ms／1.806ms | 1 |
| 当前配置，20 秒，资源计数 | 19,374 | 0.989ms | 1.908ms | 58.248ms／1.714ms | 0 |
| 当前配置，40 秒，资源计数 | 38,605 | 0.990ms | 1.971ms | 116.630ms／1.119ms | 1 |

所有上述帧 CPU 计数可用。P99 所对应帧的 CPU 不是 CPU 分布的 P99。

20 秒资源计数轮最大帧 16,999：非自愿切换 +66，其余所列计数 +0。40 秒轮最大帧 8,296，结束相对时间 8,509,758μs：非自愿切换 +5，其余所列计数 +0。40 秒轮其他 18 个 ≥10ms 帧也都有非自愿切换增加，不能以切换次数直接推算停顿毫秒数。

另有初步扩大计算范围（distance=100bps 等不同参数）的 20 秒轮，9,735 帧、最大 17.820ms／CPU 2.147ms、≥100ms 为 0；该轮不是当前配置基线，单独保留输出，不用于宣布性能改善。

## 静态检查与下一步

StorageMaintenance::enqueue 的 schedule/stats 是阻塞 Mutex，但磁盘轮转/gzip 不在这些临界区里运行。complete_delta 在四阶段计时结束和 observer 终止事件之后才安排维护，故实际锁等待会漏出四阶段计时。之前人为持锁 150ms 的实验只证明阻塞能力，不能证明自然长尾来源。

当前 driver 的 behavior_rx.borrow().clone() 在进入 select/异步等待前结束，未发现该读锁跨 await 持有。正常 Wall watch 发布已由独立 publication worker 执行；行为快照的 send_replace 仍在分析线程，不能宣布所有共享发布均无锁。

要归因真实多线程行情，仍需同一 task_id/event_id 的完整阶段与实际锁获取耗时，以及重叠区间的线程调度/等待栈。原有完整慢任务缺底层 event_id，科学事件 DEBUG 采样可能缺帧，因此不能靠邻近时间拼出结论。macOS spindump 的只读能力探测返回 exit 77（需要 root）；没有尝试 sudo 或管理员采样。原始历史临时证据目录缺失的限制仍然存在。

## 用户授权后的采样尝试

用户随后明确允许管理员采样。首次以 shell 为目标的能力检查被权限审查拦截、未执行；未绕过，改为先启动并核对授权范围内的独立 candidate_probe。

隔离进程 PID 5446，compute_start_epoch_us=1789655670703031。ps 核实其实际命令为本次诊断二进制后，执行仅目标的 `sudo -n spindump 5446 ... -onlyTarget`。本机返回 `sudo: a password is required`、退出码 1，未采集到管理员时间线；授权不能替代本机密码认证，没有索取或读取用户密码。

隔离计算仍正常完成并退出码 0：40 秒、35,675 帧、3 次 ≥100ms。最大 108.038ms／CPU 1.423ms，非自愿切换 +21，其余所列资源计数 +0；另外 103.693ms／CPU 1.795ms、切换 +10，以及 100.480ms／CPU 1.048ms、切换 +7。同样不能把这些计数解释为完整抢占等待时长。此轮没有 profiler 成功采样，不写成“采样已证实具体等待栈”。

留下 `logs/diagnostics/task-wait-WTf746/capture_candidate_os.sh`，用户可在自己的终端输入 sudo 密码。脚本只采样其直接启动的合成计算子进程，20 秒、1ms 采样；不启动正式行情、不修改优先级、不复用其他 PID。采样输出由用户 shell 保存，避免 root 拥有的报告权限问题。已通过 bash -n；管理员完整运行尚未验证。Profiler 本身可能扰动延迟，后续不能直接与无采样时的性能统计等同。

## 用户终端运行：音频保护限制

用户终端运行目标 candidate_probe PID 5689，spindump 提示 `Avoiding inspecting live processes for stackshot report due to audio running`，随后 `Unable to sample due to audio running`，退出码 69；计算退出码 0。检查证据目录 `logs/diagnostics/candidate-os-HaDIpY/`，candidate.spindump.txt 为 0 字节，没有可用于调度/等待栈归因的报告。不能以“Sampling completed”这一中间提示宣布取得有效采样。

spindump 本机帮助说明 -automation 会避免影响系统性能，例如音频爆音。未删除此参数或绕过音频保护，未主动关闭任何用户音频应用。用户可自行停止播放/录音/通话后重跑；仅凭该提示不能判断具体音频应用，也不能认定音频导致计算长尾。sample 可以提供进程用户态聚合栈，但不能等价替代本次需要的内核等待与线程状态时间线。

隔离计算的结果仍有效保留：38,094 帧，3 次 ≥100ms，最大 168.156ms／CPU 1.678ms、非自愿切换 +11，其余所列计数 +0。另有 137.741ms／CPU 1.397ms、切换 +8；111.457ms／CPU 1.151ms、切换 +16。保留“抢占参与”的证据，不将本轮解释为历史长尾根因确认或无 profiler 扰动的基准。
