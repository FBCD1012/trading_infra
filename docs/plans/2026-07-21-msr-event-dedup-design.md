# MSR Event Deduplication Design

## Goal

Prevent `MSR-REV-LONG` from registering multiple overlapping ten-minute samples for one continuous market opportunity, and make the official Alpha context report use the same ten-minute event horizon by default.

## Decision

Apply the fix at two boundaries:

- Collection: while an `MSR-REV-LONG` sample is still pending its 600-second settlement, another sample with the same rule and direction cannot be registered. Raw observations for other rules remain unchanged.
- Reporting: change the `alpha-context-edge` default event-cluster gap from 5 seconds to 600 seconds so historical raw rows are not presented as independent trades.

This preserves the append-only audit CSV. Existing rows are not deleted or rewritten.

## Alternatives Considered

1. Report-only clustering preserves the raw collector but allows the pending queue and joined research context to keep growing with overlapping MSR samples.
2. Collector-only cooldown fixes future data but leaves historical reports inflated unless every caller remembers a custom cluster gap.
3. Collection cooldown plus report clustering fixes both future registration and historical interpretation. This is the selected approach.

## Data Flow

The collector continues evaluating every 500 ms. Before registering a matched MSR candidate, it checks the pending queue for the same rule and direction. A pending sample younger than 600 seconds blocks registration even if the candidate briefly became unmatched and rearmed between evaluations. Once the settlement horizon has elapsed, the next valid opportunity can register normally.

The formal report first clusters each Alpha rule and direction stream, then assigns each independent event to the context observed at its first registration. This prevents one event from being counted again when its盘口 state changes during the settlement horizon. Its default cluster gap becomes the same 600-second horizon used by the paper settlement.

## Safety And Compatibility

- `MSR-REV-LONG` remains Paper/shadow-only and is not promoted to Live.
- No data-quality or liquidity gate is weakened.
- Pending-state JSON remains backward compatible; no schema migration is required.
- Existing raw CSV remains an audit artifact and can still be analyzed with an explicitly supplied shorter `--cluster-gap-sec`.

## Verification

- A regression test proves that a rearmed MSR signal cannot register while an earlier sample is within the 600-second pending window.
- A boundary test proves registration is allowed after the 600-second window.
- A CLI parsing test proves `alpha-context-edge` defaults to a 600-second cluster gap.
- A report test proves context changes inside one event cannot create multiple independent samples.
- Focused tests, formatting, and the complete Cargo test suite must pass before restart.
