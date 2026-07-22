# Polymarket Probability Tape Implementation Plan

**Goal:** Add a standalone, public, read-only Polymarket probability order-book collector.

### Task 1: Protocol model

1. Add failing fixtures for full books, price-level updates, best quotes, and trades.
2. Implement subscription serialization and strict probability parsing.
3. Add Market Channel PING handling and a reconnectable session function.

### Task 2: Research tape

1. Add failing tests for compact target quotes, optional level expansion, and quote calculations.
2. Implement the versioned CSV row mapping, configured asset labels, and compact-by-default storage.
3. Use the shared CSV writer and background compressed storage maintenance.

### Task 3: Configuration and runtime

1. Add failing configuration and CLI parsing tests.
2. Add `polymarket` configuration defaults and the `polymarket-probability` command.
3. Add a one-command startup script with config and environment overrides.

### Task 4: Verification

1. Run focused protocol, tape, config, CLI, and script tests.
2. Run `cargo fmt --check` and `cargo test`.
3. Run a short public-network smoke test when token IDs are supplied.
