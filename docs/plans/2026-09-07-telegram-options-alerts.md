# Telegram BTC Options Alerts Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add immediate Deribit BTC option large-trade alerts and Beijing-aligned ten-minute structure summaries to a Telegram group without blocking market-data collection.

**Architecture:** `trading-research` converts existing normalized option facts into typed notification intents and submits them to a bounded asynchronous dispatcher. `trading-infra` sends plain-text Telegram Bot API requests, while a durable research outbox preserves unsent large-trade alerts and tracks delivery independently from option fact persistence.

**Tech Stack:** Rust, Tokio, reqwest, serde/serde_json, existing durable JSONL helpers, shell launcher tests.

---

### Task 1: Pure notification protocol and scheduling

**Files:**
- Create: `crates/trading-research/src/btc_options/telegram.rs`
- Modify: `crates/trading-research/src/btc_options/mod.rs`
- Create: `crates/trading-research/tests/btc_options_telegram.rs`

**Step 1: Write the failing tests**

Add tests proving that official and empirical large trades produce distinct stable IDs, recovery trades are not live-alert eligible, ten-minute boundaries are Beijing-aligned, one boundary is emitted once, and messages render missing values as `N/A`.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_telegram`

Expected: FAIL because the Telegram notification protocol does not exist.

**Step 3: Write minimal implementation**

Implement typed notification intents, stable identity generation, live-session watermark checks, boundary calculation, scheduler state, and plain-text message renderers. Cap rendered output below 4,000 characters.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-research --test btc_options_telegram`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/btc_options/telegram.rs crates/trading-research/src/btc_options/mod.rs crates/trading-research/tests/btc_options_telegram.rs
git commit -m "feat(options): define Telegram alert protocol"
```

### Task 2: Telegram transport

**Files:**
- Create: `crates/trading-infra/src/telegram_bot.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Create: `crates/trading-infra/tests/telegram_bot.rs`

**Step 1: Write the failing tests**

Use a local HTTP test server to assert `sendMessage` request fields, plain-text operation, successful response parsing, 429 `retry_after` extraction, transient error classification, and token redaction.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-infra --test telegram_bot`

Expected: FAIL because the transport module does not exist.

**Step 3: Write minimal implementation**

Add a client that accepts a base URL for testing, builds the production Bot API URL internally, sends `chat_id`, `text`, and `disable_web_page_preview`, and returns structured retry/permanent outcomes without exposing the token.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-infra --test telegram_bot`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/telegram_bot.rs crates/trading-infra/src/lib.rs crates/trading-infra/tests/telegram_bot.rs
git commit -m "feat(infra): add Telegram bot transport"
```

### Task 3: Durable bounded dispatcher

**Files:**
- Create: `crates/trading-research/src/btc_options/telegram_dispatch.rs`
- Modify: `crates/trading-research/src/btc_options/mod.rs`
- Create: `crates/trading-research/tests/btc_options_telegram_dispatch.rs`

**Step 1: Write the failing tests**

Test that large trades survive queue saturation in a durable outbox, summaries coalesce to the newest boundary, delivered IDs prevent duplicates after restart, retry delay is bounded, and a failing sender does not block producer submission.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_telegram_dispatch`

Expected: FAIL because dispatcher and outbox are absent.

**Step 3: Write minimal implementation**

Add an append-only intent journal plus atomically replaced delivery-state file. Build a bounded Tokio channel facade with non-blocking submission and a sender loop that drains pending intents, honors retry outcomes, and coalesces summaries.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-research --test btc_options_telegram_dispatch`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/btc_options/telegram_dispatch.rs crates/trading-research/src/btc_options/mod.rs crates/trading-research/tests/btc_options_telegram_dispatch.rs
git commit -m "feat(options): add durable Telegram dispatcher"
```

### Task 4: Integrate Deribit live facts

**Files:**
- Modify: `crates/trading-research/src/bin/btc_options_deribit_research.rs`
- Modify: `crates/trading-research/src/btc_options/deribit_runtime.rs`
- Modify: `crates/trading-research/tests/btc_options_deribit_runtime.rs`
- Create: `crates/trading-research/tests/btc_options_telegram_integration.rs`

**Step 1: Write the failing tests**

Test that a live classified trade creates one immediate intent, reconnect overlap creates none, historical recovery persists without alerting, and a completed Beijing ten-minute boundary creates exactly one summary using its matching large-trade window.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_telegram_integration`

Expected: FAIL because the live binary has no notification integration.

**Step 3: Write minimal implementation**

Initialize the dispatcher only when both environment variables exist. Submit live large-trade intents after normalization and persistence. Feed completed large-trade windows plus the latest portrait into the boundary scheduler. Report notification health without printing secrets.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-research --test btc_options_telegram_integration --test btc_options_deribit_runtime`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/bin/btc_options_deribit_research.rs crates/trading-research/src/btc_options/deribit_runtime.rs crates/trading-research/tests/btc_options_deribit_runtime.rs crates/trading-research/tests/btc_options_telegram_integration.rs
git commit -m "feat(options): publish Deribit facts to Telegram"
```

### Task 5: Operator launcher and documentation

**Files:**
- Modify: `scripts/start_btc_options_research.sh`
- Create: `scripts/tests/test_btc_options_telegram_launcher.sh`
- Modify: `README.md`

**Step 1: Write the failing launcher test**

Assert that zero credentials disables Telegram, one credential fails clearly, two credentials enable it without rendering their values, and the launcher starts no unrelated service.

**Step 2: Run test to verify it fails**

Run: `bash scripts/tests/test_btc_options_telegram_launcher.sh`

Expected: FAIL because launcher validation and status output are absent.

**Step 3: Implement launcher validation and docs**

Keep the existing one-command launcher. Document BotFather/group setup, environment variables, safe startup, notification semantics, and `RESEARCH ONLY · NO TRADE` behavior.

**Step 4: Run focused verification**

Run:

```bash
bash scripts/tests/test_btc_options_telegram_launcher.sh
cargo test -p trading-infra --test telegram_bot
cargo test -p trading-research --test btc_options_telegram --test btc_options_telegram_dispatch --test btc_options_telegram_integration
cargo fmt --all -- --check
cargo check --workspace
```

Expected: all commands PASS.

**Step 5: Commit**

```bash
git add scripts/start_btc_options_research.sh scripts/tests/test_btc_options_telegram_launcher.sh README.md
git commit -m "docs(options): add Telegram group alert launcher"
```

