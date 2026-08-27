# Wall V2 partition finalization and recovery

## Defect

The asynchronous Wall V2 recorder drained queued rows on shutdown but left the
active topology and lifecycle partitions as `.csv.staging`. Startup recovery
only reopened staging for the same run when another row arrived. A stopped run
therefore had no immutable `.csv.gz` partition or checksum manifest.

## Correction

- Graceful recorder shutdown now drains the command queue and publishes both
  active permanent partitions before returning.
- Publication errors propagate through the recorder worker and are reported by
  the runtime shutdown path.
- Recorder startup discovers staging owned by prior run IDs, validates every
  row's schema, symbol, run ID, config hash, hour and expected path, and then
  publishes it atomically.
- Low-disk startup preserves staging instead of attempting recovery below the
  configured disk floor.
- Empty active staging is removed on successful shutdown.

No Wall V2 schema, payload, model artifact, strategy decision or trading mode
changed.

## Verification

- `cargo test -p trading-infra --all-targets`: 97 passed.
- `cargo test -p trading-runtime --all-targets`: 693 library, 5 display and 2
  replay tests passed.
- An isolated dry-run on `127.0.0.1:8797` recovered four historical staging
  files from two stopped runs. The decompressed SHA-256 values and row counts
  were identical to the pre-recovery staging files.
- A controlled stop of the new run published both its topology and lifecycle
  partitions and left zero Wall V2 staging files.
- The existing service on `127.0.0.1:8787` remained running throughout.
