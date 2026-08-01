# Compact Startup And Poly Supervision Design

## Goal

Make the top-level one-command runtime visually consistent and operationally complete: replace four unstyled white startup messages with a compact semantic startup brief, automatically supervise the Polymarket probability producer, and report stale Poly data as an outage instead of an endless rollover.

## Confirmed root causes

### Unstyled startup output

The shell dashboard and self-checks use `scripts/lib/terminal_ui.sh`, but four later messages are emitted by direct Rust `println!` calls:

- strategy process boot;
- settlement control-plane diagnostics;
- strategy-layer summary;
- market-stream start.

These messages bypass the semantic terminal palette and width-aware layout. Their long compound fields therefore render as bright terminal-default white and wrap at arbitrary positions.

### Poly stuck on rollover

The current top-level `scripts/start_services.sh` launches only `liquidity-serve` and `run`. It does not launch `polymarket-probability`; only the research wrapper currently owns that sidecar. At diagnosis time, the active service processes had run for about fourteen minutes while the resolved-asset and latest-quote files had stopped updating more than seven hours earlier.

The terminal status has a second defect. When no directional contract is active, its stale-registry check selects the latest expiry across every Polymarket contract kind. A longer-lived Touch or terminal target can therefore mask an expired directional registry, causing the code to emit `状态=等待换期` indefinitely instead of reporting a stopped producer.

## Chosen architecture

### Four-line startup brief

The existing four Rust lifecycle messages remain at their natural lifecycle boundaries but adopt one consistent compact contract:

```text
[RUNTIME]    BTCUSDT PERPETUAL · DRY-RUN · LIQUIDITY LINKED
[SETTLEMENT] WAL/OK · pending 0 · overdue 0 · retry 0 · lanes LEGACY
[STRATEGY]   LIVE 1 · PAPER 3 · RESEARCH 11 · 10m aligned · POLY 2x5m
[MARKET]     STREAMS ARMED · REALTIME ALPHA
```

Exact values remain data-driven. The base line is muted gray-green; section labels and normal values use restrained green; `READY`, `LIVE`, `OK`, `LINKED`, and `ARMED` use bright phosphor green; warnings and failures retain amber/red. Terminal-default white is not used.

Verbose mode keeps its existing diagnostic output. Quiet/default mode receives the compact brief. Full settlement database details and the trace command already exist in the shell's fixed startup panel, so the Rust brief does not repeat them.

### Top-level Poly sidecar ownership

For a standalone top-level `start_services.sh` session:

1. build the shared binary once;
2. inspect the configured Polymarket research and discovery inputs;
3. launch `target/<profile>/trading_system polymarket-probability --config ...` directly;
4. record its PID, include it in self-checks, monitor it with the other services, and stop/wait it during cleanup.

The launcher must not invoke `cargo run` after the binary has already been built.

When `BTC_ALPHA_PARENT_SESSION=1`, `start_services.sh` does not launch a Poly sidecar. `start_clean_research.sh` remains the owner in that composed session, preventing duplicate collectors and duplicate writes.

If Polymarket research/discovery is disabled or no source is configured, the sidecar state is `BYPASSED`, not an error.

### Truthful Poly terminal state

Directional status calculations use only directional assets (`contract_kind=Directional` or an explicit directional side). Long-lived Touch and target contracts cannot keep the directional feed looking healthy.

If no directional market is active:

- within the configured rollover grace window, emit the compact rollover state;
- after grace, if the last directional registry is stale, emit `状态=采集器停更`, the data age, and `自动换期=失败`;
- if no assets have ever been resolved, emit a clear waiting/initialization state.

The heartbeat continues to compress only a genuine short rollover into `Poly 换期`. A stopped collector receives its own detailed red line so the operator can see the data age and failure reason.

## Lifecycle and failure handling

- `POLYMARKET_PID` is initialized before traps are installed.
- Cleanup stops the Poly sidecar before waiting for it and remains safe when it was bypassed or already exited.
- The main supervision loop treats an unexpected Poly exit as a service failure when the sidecar was required.
- The launcher does not delete or reset stale Poly files; the sidecar refreshes them normally after restart.
- Network/feed errors remain visible and do not weaken quote-age or contract-alignment gates.
- Existing research-wrapper ownership remains unchanged.

## Testing

Tests must prove:

- quiet startup formatting produces exactly four compact semantic lines without the old Chinese prose prefixes or repeated trace command;
- terminal styling uses the muted/green palette and contains no default-white style;
- a mixed registry with expired directional contracts and a future Touch contract reports the directional producer as stopped;
- a genuine grace-window gap still reports rollover;
- `start_services.sh` launches the binary's `polymarket-probability` command only for a top-level configured session;
- parent sessions cannot start a duplicate Poly producer;
- cleanup and the supervision loop include the Poly PID;
- disabled/unconfigured Poly is bypassed cleanly;
- shell syntax, focused display/context/launcher tests, and the full Rust suite pass.

## Behavior boundary

This change repairs runtime orchestration and display truthfulness. It does not alter probability calculations, Poly sampling rules, Alpha decisions, ten-minute pricing, settlement outcomes, persistence schemas, trace semantics, or CSV contents.
