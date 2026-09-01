# Wall Topology Compact V2 Design

## Goal

Reduce permanent Wall V2 topology storage from the observed compressed rate of roughly 2.6 GiB per day to no more than 600 MiB per day without changing wall inference, API output, one-second sampling, or historical auditability.

## Invariants

- `LiquidityApiSnapshotV2`, wall candidates, lifecycle interpretation, spoof evidence, and downstream semantics do not change.
- Every persisted topology segment remains exactly reconstructable, including order and floating-point values.
- The recorder remains asynchronous and may not block market-data processing.
- Existing `wall_topology.v1` CSV/GZip partitions and manifests remain readable and immutable.
- A restart may recover open staging data without duplicating or losing completed records.
- Low-disk behavior continues to pause only V2 research persistence.

## Storage Protocol

Introduce `wall_topology.v2` as a persistence-only protocol. It stores the snapshot envelope once and represents bid and ask segments as column-oriented arrays rather than repeated JSON objects.

Each side contains parallel arrays for:

- inner and outer BPS;
- inner and outer price;
- level count;
- quantity and notional;
- side and cumulative notional share;
- compact boundary-reason bit mask;
- target-share vectors;
- optional gap BPS.

The encoder validates equal column lengths, finite numeric values, valid reason masks, side ownership, and segment order. The decoder reconstructs the existing `EmpiricalLiquiditySegmentV1` values exactly. Runtime APIs continue to use the existing structure and never expose the compact wire shape.

## Partition Writer

V2 topology partitions use an appendable compressed staging stream. Each record is encoded in the compact protocol and appended to the current UTC-hour staging file. The stream format must support:

- append after a clean restart;
- recovery of all complete records after a truncated final write;
- atomic publication of the completed hour;
- immutable final data plus manifest containing schema, row count, time bounds, uncompressed logical checksum, and compressed-file checksum.

Lifecycle V2 files and raw depth/trade tapes are unchanged. V1 topology recovery remains in the compatibility reader; new runs write only topology V2.

## Compatibility And Recovery

Provide one topology reader facade that detects V1 or V2 from the manifest/schema and yields the same decoded topology observation type. V1 data is never rewritten. A V2 staging recovery truncates only an incomplete compressed tail and preserves every complete record. Conflicting immutable final partitions continue to fail closed.

## Observability

Recorder health adds logical bytes, compressed bytes, compression ratio, and topology rows written. Existing low-disk fields remain unchanged. These fields are diagnostic only and do not enter models or wall decisions.

## Testing And Acceptance

- Golden V1 and V2 records decode to identical topology observations.
- Randomized segment sets round-trip bit-exactly for finite floating-point inputs.
- A truncated final staging record recovers all earlier records and no partial record.
- Same-hour restart appends without duplication; hourly publication remains immutable and checksum verified.
- Fixed depth replay produces identical API snapshots, wall candidates, lifecycle events, and compact decoded topology.
- Recorder queue saturation and low-disk behavior remain non-blocking.
- Measured compressed projection on a representative live sample is at most 600 MiB per day.
- Workspace format, check, tests, release build, and the Wall V2 performance benchmark pass.

