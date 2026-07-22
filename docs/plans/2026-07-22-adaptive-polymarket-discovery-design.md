# Adaptive Polymarket Discovery Design

## Goal

Reduce routine Gamma API TLS handshakes while keeping 5-minute and 15-minute contract rollover discovery responsive.

## Scheduling

The discovery worker uses a pure scheduling function driven by UTC epoch seconds and configured auto-market horizons.

- Normal refresh interval: 60 seconds.
- Rollover refresh interval: 5 seconds.
- Fast window before a contract boundary: 45 seconds.
- Fast window after a contract boundary: 30 seconds.

For every configured auto-market horizon, the scheduler measures time to the next aligned boundary and time since the previous boundary. If any horizon is inside either fast window, the worker uses the rollover interval. Otherwise it uses the normal interval.

## Configuration

Keep `discovery_refresh_secs` as the normal interval for backward compatibility. Add:

- `discovery_rollover_refresh_secs`
- `discovery_rollover_lead_secs`
- `discovery_rollover_grace_secs`

All interval values are clamped to at least five seconds at runtime. Zero lead or grace disables that side of the rollover window.

## Runtime

Replace the fixed Tokio interval with a dynamic sleep loop. After each discovery pass, recompute the next delay from the current UTC time so the worker automatically enters and exits fast mode without restarting.

This change does not alter Gamma response parsing, asset replacement, WebSocket subscriptions, probability calculations, Alpha, Paper, or Live behavior.

## Verification

- Pure unit tests cover ordinary time, pre-rollover, post-rollover, 5m/15m horizon selection, disabled windows, and minimum interval clamping.
- Configuration tests verify defaults and `config.yaml` values.
- Existing Polymarket and full-project tests must remain green.
