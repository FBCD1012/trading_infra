# Polymarket Research Context Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a research-only, no-lookahead Polymarket context join for Alpha and microstructure samples.

**Architecture:** The Polymarket collector publishes an atomic latest-quote snapshot. A new app-level joiner consumes successful sample references and writes a normalized sidecar CSV with strict as-of validity. The clean research launcher owns the collector process; live strategy behavior remains unchanged.

**Tech Stack:** Rust, Tokio, Serde JSON, shared CSV writer, Bash supervision, Cargo tests.

---

### Task 1: Latest quote snapshot

1. Write failing tests for atomic snapshot shape and configured-token filtering.
2. Add latest quote snapshot types and atomic writer to the Polymarket collector.
3. Add configurable snapshot path.

### Task 2: Strict as-of joiner

1. Write failing tests for matched, stale, future, and missing quotes.
2. Implement `ResearchSampleRef` and normalized join rows.
3. Append rows with schema protection, retention, and storage SLO reporting.

### Task 3: Sample hooks

1. Write failing collector tests for successful-sample references.
2. Return references from Alpha registration and microstructure sample writes.
3. Route references through the app-level joiner only after successful source writes.

### Task 4: Research startup

1. Write failing script tests for conditional sidecar ownership and cleanup.
2. Start the Polymarket collector from `start_clean_research.sh` only when enabled and configured.
3. Keep `start_services.sh` and live Alpha unchanged.

### Task 5: Verification

1. Run focused tests and Bash syntax checks.
2. Run `cargo fmt --check` and `cargo test`.
3. Run a short public-network research smoke test and inspect the joined CSV.
