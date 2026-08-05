# Rust Engine Generation Archive Design

**Date:** 2026-07-30

## Goal

Replace the Python engine-generation archiver with one modular Rust subsystem that
can plan, archive, verify, and optionally start a fresh research generation.

This is operational engine tooling. It does not define or change any Alpha model,
trigger rule, or ten-minute event lifecycle.

## Public interface

The existing `trading_system` binary gains one command:

```text
trading_system archive-generation plan [OPTIONS]
trading_system archive-generation run [OPTIONS] [--start-after]
trading_system archive-generation verify --archive <PATH>
```

Common options are `--root`, `--config`, `--archive-root`, and `--run-id`.
Defaults preserve the current archive location and config file.

`run --start-after` performs the verified archive first. Only after success does it
replace itself with `scripts/start_all_research.sh`, preserving the
existing graceful-shutdown owner instead of creating a second supervisor.

## Module boundaries

- `archive/mod.rs`: public request/result types and workflow entry points.
- `archive/inventory.rs`: typed-config allowlist, templates, rotations, SQLite
  companions, safe path resolution, and frozen file snapshots.
- `archive/safety.rs`: project-writer detection and SQLite integrity checks.
- `archive/transaction.rs`: move journal and conflict-safe rollback.
- `archive/manifest.rs`: stable JSON schemas and atomic durable writes.
- `archive/bundle.rs`: native tar/gzip creation, member verification, and SHA-256.

The command dispatcher only translates CLI arguments and prints results. It does
not contain archive policy.

## Archive contract

The Rust implementation preserves the existing directory layout:

```text
artifacts/runtime_resets/fresh_research/<generation>/
  files/<repository-relative paths>
  manifest.json
  archive-event.json
  research-generation.tar.gz
  research-generation.tar.gz.sha256
```

The manifest keeps schema version 1 and the existing file record fields so prior
archives and operational tooling remain compatible.

## Transaction and interruption behavior

1. Resolve and validate repository, config, and archive paths.
2. Build a deterministic inventory from the loaded Rust `Config`.
3. Freeze size, modification time, and SHA-256 for every file.
4. Refuse an existing generation ID or active project writer.
5. Run SQLite `quick_check` before moving database files.
6. Move every source under `files/`, recording each move.
7. Write manifest and event files atomically.
8. Create the compressed bundle and reopen it.
9. Verify the exact member set, size, and SHA-256 of every payload.
10. Publish the final tarball and checksum atomically.

Any error or termination before publication rolls moved files back in reverse
order. Rollback never overwrites a newly created active path.

## Python cleanup

After Rust feature parity and tests:

- delete `scripts/archive_fresh_research.py`;
- delete `scripts/tests/test_archive_fresh_research.py`;
- update active README and current operational documentation.

Backfill, sanitation, terminal dashboard, signal proxy, and their tests remain.
They have separate responsibilities and are outside this migration.

## Testing

Tests cover typed-config inventory, rotations and companions, path escape and
symlink refusal, deterministic plans, successful archive and verification,
SQLite corruption refusal, duplicate generation refusal, injected move/bundle
failure rollback, archive tampering detection, CLI parsing, and start-after
gating. Final verification includes focused tests, the full Rust suite, formatting,
shell syntax, and a real empty-generation plan against the repository.
