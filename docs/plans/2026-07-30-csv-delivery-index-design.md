# CSV Delivery Index Design

## Problem

Every kernel settlement adapter reloads its complete CSV id set before delivering
each result. The microstructure lane delivers frequently and its active CSV is tens
of megabytes, so repeated full parsing saturates the strategy process and blocks
market-stream consumption.

## Design

Add one reusable in-memory `CsvDeliveryIndex` owned by each adapter.

- Load ids lazily on the first kernel delivery from all active, rotated, compressed,
  and legacy-compatible sources.
- Answer subsequent duplicate checks from memory.
- Add an id to the cache only after the corresponding CSV/SLO write succeeds.
- Rebuild the cache after process restart so crash-after-write-before-ack replay
  still detects the row already present on disk.
- Keep shadow mode free of official-output reads and writes.

Apply the index to all six settlement lanes so the same growth failure cannot move
from microstructure to another CSV later.

No settlement rules, result values, CSV schemas, rotation rules, database state, or
freshness thresholds change.

## Verification

- A red/green unit test proves a loaded index no longer reopens its source.
- Existing per-adapter restart-idempotency tests remain green.
- Settlement integration tests and the complete Rust suite pass.
- A release build succeeds before restart.
