# Engine Generation Archive and Graceful Shutdown Design

> **Migration note (2026-07-30):** The archive portion is now superseded by
> `2026-07-30-rust-engine-generation-archive-design.md`. Runtime shutdown still
> follows `2026-07-30-single-ctrl-c-exit-design.md`; the signal-proxy design
> below is retired. Archive commands use the native Rust CLI.

## Goal

Retire every active data file produced by the current engine generation into a
verified recoverable archive, then correct the runtime lifecycle so one
`Ctrl-C` causes one ordered, observable and fully drained shutdown.

This is engine state planning and process lifecycle management. It does not add
an event model, strategy model, trigger model, or learned decision component.

## Confirmed failure

The current runtime is a nested shell tree:

```text
public launcher
  -> all-strategy owner
    -> restart supervisor
      -> clean-research owner
        -> service owner
          -> strategy runtime
          -> liquidity runtime
          -> cache refresher
        -> Polymarket collector
    -> Alpha report watcher
    -> microstructure report watcher
```

Several layers install independent `INT`, `TERM`, and `EXIT` cleanup traps.
Without terminal-session isolation, one terminal interrupt reaches several
coordinators and Rust children at once. Those coordinators then traverse and
signal overlapping process trees.

The strategy begins a cooperative drain when it receives `SIGINT`, but its
runtime recorder and storage-maintenance workers each permit up to 30 seconds
to flush. The parent process-tree helper currently allows about three seconds
before escalating to `SIGTERM`. The strategy does not currently route
`SIGTERM` through its cooperative shutdown path, so a parent can terminate it
while it is flushing. The liquidity service has no explicit shutdown path for
the HTTP server, depth-tape recorder, storage-maintenance worker, or engine
tasks. Bash subsequently prints the observed `Terminated: 15` job notices.

Increasing a timeout or hiding the notices would leave the ownership defect
unchanged.

## Archive boundary

The archive represents one complete engine generation, not only formal labels.
It contains:

- settlement SQLite, WAL and SHM;
- formal samples, markouts, pending checkpoints, fitted state, governance
  state, validation state and generated reports;
- decision logs and managed rotations;
- Alpha shadow and liquidity-readiness audit logs and managed rotations;
- depth-delta tapes and managed rotations;
- Polymarket probability tapes and managed rotations;
- current Polymarket quote state;
- liquidity wall state;
- current liquidity health and snapshot caches.

The following remain outside the active-generation archive:

- files already marked `.legacy`;
- offline backfill/source caches;
- replay inputs that are not written by the active runtime;
- historical candidate-search inputs not referenced by the current config;
- resolved-market discovery metadata that remains valid independently of the
  strategy and lifecycle engine;
- unrelated logs and user output.

Archiving moves exact files into
`artifacts/runtime_resets/fresh_research/<generation>/files/`. It does not
truncate or delete them. A manifest records size, mtime and SHA-256. A tarball
is created, reopened, and every member is rehashed before a verified event and
tarball checksum are reported. Any failure rolls moved files back.

## Signal ownership

The public launcher is the only owner of terminal signals.

A small standard-library signal proxy starts the selected launcher in a new
session. The first `SIGINT`, `SIGTERM`, or `SIGHUP` is forwarded only to the
immediate lifecycle owner PID, never broadcast to the whole descendant process
group. Repeated terminal interrupts do not start competing shutdown flows.

Every nested coordinator retains responsibility for only its direct children.
It receives a forwarded stop request from its parent, enters cleanup once, asks
its direct children to stop, waits for them, and escalates only children that
exceed the documented drain budget.

The animated terminal dashboard follows the same rule: forward to the child
owner PID, not the child process group.

## Ordered shutdown

The all-strategy owner performs these transitions:

1. Enter `stopping` once and prevent supervisor restart.
2. Request the supervisor/runtime tree to stop.
3. Stop report watchers so no report is produced from a partially closed
   generation.
4. Wait for the runtime owner to finish its drain.
5. Reap every direct child and write final stopped status.

The service owner performs these transitions:

1. Stop the periodic cache refresher.
2. Request strategy, liquidity, and owned Polymarket services to stop.
3. Allow independent services to drain concurrently.
4. Reap each direct child.
5. Escalate only named survivors after the drain deadline.

The strategy runtime handles both `SIGINT` and `SIGTERM` through the same
shutdown future, stops scanning, flushes the runtime recorder, drains storage
maintenance, and then exits.

The liquidity runtime handles both signals through the same shutdown future,
stops HTTP intake, stops engine producers, drains the depth-tape recorder,
drains storage maintenance, joins owned tasks, and then exits.

## Observability

Shutdown output names lifecycle states and services:

```text
[停止] 已接收退出请求，停止产生新样本
[排空] 策略记录器
[排空] 盘口记录器
[完成] 策略服务已安全退出
[完成] 盘口服务已安全退出
```

Forced termination is exceptional and explicit:

```text
[强制] 盘口服务超过 70s 未退出，发送 SIGKILL pid=...
```

Normal shutdown must not print anonymous `Terminated: 15` lines.

## Verification

Tests must prove:

- the expanded archive inventory contains the complete active generation and
  still excludes reusable/history-only inputs;
- archive rollback and tarball verification still hold;
- terminal signals reach only the immediate lifecycle owner;
- repeated interrupts initiate one cleanup flow;
- direct children are reaped without anonymous shell job notices;
- strategy `SIGINT` and `SIGTERM` use the same drain path;
- liquidity shutdown drains its recorder and maintenance worker;
- launcher syntax and existing service wiring remain valid;
- an end-to-end disposable process harness exits once and leaves no descendants.
