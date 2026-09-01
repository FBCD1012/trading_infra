# Wall Topology V2 Reliability Closure Design

## Goal

Complete the Wall Topology compact-storage milestone without changing wall detection, model inputs, probability outputs, or public historical schemas.

## Decisions

### Fault isolation

A malformed topology observation is a rejected research record, not a recorder-fatal error. The recorder must retain liveness and continue processing later depth, trade, topology, and lifecycle commands. Health exposes worker liveness, rejected topology rows, and the last persistence error. Shutdown still reports a worker panic or unrecoverable partition failure.

### Honest storage projection

Daily topology storage projection uses only finalized evidence:

`published_compressed_bytes / published_rows * 86,400`

Active, unpublished rows do not enter either side of the estimate. Health reports `None` until at least one verified partition is published. Published row and byte counters advance atomically from the verified manifest.

### Streaming hourly publication

The active writer keeps the append-only, independently checksummed staging journal but does not keep a second in-memory vector of all hourly rows. At publication it scans complete staging frames in order, validates and binary-encodes each record into a temporary logical stream, then streams that file through XZ level 9 into a temporary compressed file. Hashes, byte counts, row counts, and time bounds are accumulated during the streams. Data is renamed before the manifest, directory metadata is synced, and staging is removed only after the published partition verifies.

The first row of a new hour may wait for the previous hour to publish, but the recorder remains isolated from the market thread. The 8,192-command queue is measured under a full-hour fixture; publication must not cause dropped commands at the supported one-second topology rate plus current depth/trade traffic assumptions.

## Compatibility

- `wall_topology.v1` and `wall_topology.v2` audit readers remain supported.
- Existing V2 binary row and manifest schemas remain unchanged.
- Existing data and manifest filenames remain readable.
- Wall topology values round-trip bit-exactly.
- Low-disk behavior still pauses only V2 research persistence.

## Acceptance

- One invalid topology increments rejection diagnostics and later valid commands persist.
- Recorder liveness is visible while running and false after worker exit.
- Daily projection is unchanged while an active unpublished hour grows.
- A 3,600-row full-hour fixture publishes and verifies without retaining all decoded rows.
- Publication reports zero queue drops in the supported-load stress test.
- Focused tests, workspace format/check/test, release build, and isolated runtime acceptance pass.
