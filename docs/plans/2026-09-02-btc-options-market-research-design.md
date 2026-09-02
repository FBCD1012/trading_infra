# BTC Options Market Research V1 Design

## Purpose

Build an isolated, research-only BTC options market observer. It explains the current options market through auditable market facts and deterministic summaries. It does not train a model, emit a trading signal, change M2/M3/Path Risk/joint probability, or start unrelated services.

## Architecture

- `trading-infra` owns Binance Options transport and wire decoding because HTTP/WebSocket I/O belongs to infrastructure.
- `trading-research` owns option-domain normalization, deterministic cross-sectional analysis, persistence orchestration, and the operator CLI.
- `scripts/start_btc_options_research.sh` owns only this collector process, validates its prerequisites, and cleans up its lock/process on exit.
- No dependency is added to `trading-runtime`; no live strategy consumes this V1 output.

## Data Scope

V1 supports BTC only. The collector obtains the live contract catalogue and retains contracts that are active BTC options. For each contract it records, when supplied by Binance:

- symbol, underlying, expiry, strike, call/put, contract status;
- event and local receipt timestamps;
- mark price and index/underlying price;
- bid/ask price and quantity;
- mark, bid, and ask implied volatility;
- Delta, Gamma, Theta, and Vega;
- open interest, volume, and trade information.

Missing exchange fields remain absent. The collector must not manufacture zeroes, Greeks, implied volatility, or open interest.

## Deterministic Market Portrait

Once per minute, V1 derives an explanatory BTC options portrait:

- nearest listed expiry and selected ATM strike;
- ATM implied volatility by expiry;
- near-to-far implied-volatility term structure;
- 25-delta put/call skew when both wings have fresh usable quotes;
- put/call open-interest and volume ratios;
- gamma concentration by strike and the highest-concentration strike range;
- spot/index distance to the nearest major strikes.

ATM is selected by minimum absolute strike distance to the fresh underlying/index price. Delta-based measures use the listed contract whose absolute delta is closest to 0.25 on each wing; the portrait records the achieved delta distance so it cannot imply an exact 25-delta observation when the chain is sparse. Aggregates state their sample count and coverage.

The renderer may translate values into neutral descriptions such as `near IV below far IV` or `puts priced above calls`. It must not label the market bullish/bearish or recommend a trade in V1.

## Freshness and Quality

The collector distinguishes connectivity, catalogue readiness, quote freshness, analytical coverage, and persistence health.

- A contract is fresh only when its required quote timestamp is inside the configured freshness limit.
- A metric is `Unavailable` when required legs are missing, stale, crossed, non-finite, or invalid.
- A partial chain remains visible with explicit usable/total contract counts.
- Reconnects refresh the catalogue and rebuild in-memory state without inventing observations.
- Repeated transport failures use bounded backoff and remain visible in the CLI.

No stale value is silently carried forward as current.

## Persistence

V1 writes to a dedicated directory under `logs/btc_options_research_v1`:

- `contract_catalogue_v1.json`: atomic current catalogue snapshot;
- `option_quotes_v1/YYYY-MM-DD/HH.csv.gz`: raw normalized quote partitions;
- `btc_option_portraits_v1.csv`: append-only minute portraits;
- `btc_options_research_state_v1.json`: atomic liveness/quality state;
- a process lock owned by the launcher/collector lifecycle.

Rows carry schema version, run ID, source event time, local receipt time, and configuration hash. Storage protection pauses new research persistence rather than deleting historical data or stopping unrelated trading-system processes.

## CLI

The single-purpose command displays only BTC options research:

```text
[BTC期权] 近月=2026-09-25 | ATM=80000 | 合约=182/186
[波动率] ATM IV=46.2% | 近月→远月=46.2%→49.1%
[偏斜] 25Δ Put-Call=+3.1vol | 实际Δ=0.24/0.26
[持仓] Put/Call OI=0.84 | Gamma集中=78000–82000
[质量] 行情年龄=420ms | 覆盖=97.8% | 状态=可用
```

The display updates in place between material events. It prints reconnects, quality transitions, and persistence failures as durable lines. `Ctrl-C` stops and reaps only processes owned by this launcher.

## Configuration

A dedicated `btc_options_research` section controls:

- enabled flag (default false);
- BTC underlying selector;
- Binance Options REST and stream endpoints;
- catalogue refresh interval;
- quote freshness limit;
- portrait interval;
- expiry horizon and minimum quote requirements;
- output directory and storage protection threshold;
- optional proxy inherited through the repository's existing Binance proxy convention.

Configuration is validated at startup. V1 rejects non-BTC selectors.

## Verification

Tests cover wire decoding, BTC-only filtering, expiry/strike parsing, freshness rejection, ATM selection, sparse 25-delta matching, term structure, put/call ratios, gamma concentration, missing-value preservation, deterministic output, persistence recovery, launcher isolation, and signal cleanup. Workspace architecture tests must prove runtime does not depend on this research module.

## Release Boundary

This is `RESEARCH ONLY · NO TRADE`. Publishing data or summaries does not authorize use by any strategy or probability model. Any later integration requires a separately versioned dataset, causal feature contract, Future OOS evaluation, and explicit approval.
