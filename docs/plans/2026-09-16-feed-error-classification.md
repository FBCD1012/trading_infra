# Feed Error Classification Implementation Plan

**Goal:** Classify five market feeds accurately without changing transport or recovery.

**Architecture:** Inspect typed errors across the anyhow chain first; use specific message patterns only as fallback. Preserve unknown errors and full chains. Emit additive classification version and basis metadata.

**Tech Stack:** Rust, anyhow, std::io, tokio-tungstenite, serde_json.

## Approved design

Separate idle/connect/read-write timeout, DNS/refused/reset/unreachable, TLS EOF/certificate/handshake, peer close/stream end/protocol, downstream channel and parsing failures. Do not infer user actions or alter health/retry rules.

## Steps

1. Add regression tests in liquidity_feed_observability.rs for recorded idle/TLS failures, typed errors with misleading outer context, channel closure, stream end and unknown errors.
2. Run focused tests and confirm classification failures.
3. Implement chain-first classifier and additive event metadata.
4. Run focused runtime tests, formatting and workspace checks. Preserve live processes and research files; do not promote or restart.
