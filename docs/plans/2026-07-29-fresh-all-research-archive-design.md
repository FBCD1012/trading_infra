# Fresh All-Research Archive Design

## Goal

Provide one safe command that retires every dataset capable of contaminating a
new research generation, preserves every retired byte in a recoverable verified
archive, and then starts the complete research stack with empty active paths.

The operator command is:

```bash
bash scripts/start_fresh_all_research.sh
```

## Generation boundary

The reset boundary covers generated inputs, labels, pending state, fitted model
state, validation state, and reports that can enter or describe formal research
conclusions. It includes the six settlement lanes:

- ten-minute pricing;
- Poly two-leg research;
- cross-market probability;
- Alpha context;
- Alpha paper;
- microstructure.

It also includes the settlement SQLite database and its WAL/SHM companions,
managed rotations of formal sample/markout CSVs, frozen/candidate state, fitted
fair/Markov/fusion models, and generated research reports.

Raw market evidence and operational audit sources remain in place: Binance and
Polymarket feed tapes, replay inputs, decisions, liquidity health/readiness,
SLO/risk artifacts, and trace archives are not training labels and are not
retired by this workflow. The retired settlement database itself remains in the
archive, preserving its embedded trace evidence.

## Archive semantics

This workflow never truncates or deletes a research file.

1. Refuse to proceed while a `trading_system` process from this checkout is
   running or the configured liquidity port is owned by the project.
2. Resolve an explicit allowlist of active paths from `config.yaml` plus known
   derived pending paths and managed rotations.
3. Reject directories, symlinks, paths outside the repository, duplicate paths,
   and the archive destination itself.
4. Record each source path, byte length, modification time, and SHA-256 before
   moving anything.
5. Atomically move each source into
   `artifacts/runtime_resets/<run_id>/files/`, preserving its repository-relative
   path.
6. Write `manifest.json` and `archive-event.json`, then create
   `research-generation.tar.gz` and its SHA-256 file.
7. Re-open the tarball, verify its member list and every archived file hash.
8. Keep both the moved uncompressed originals and the verified tarball.

If any move, manifest write, compression, or verification step fails, move every
already-retired file back to its original active path and do not start services.

No shell glob is used to move data. Rotation and report discovery produces a
concrete path inventory first; only that frozen inventory may be moved.

## Full research startup

After successful verification, the wrapper uses `exec` to start
`scripts/start_all_strategy_research.sh` with the selected config and bind
address. That existing owner starts and supervises:

- liquidity and realtime market feeds;
- Live, Paper, and Research Alpha evaluation;
- ten-minute M0/M3/M5/M8 sampling and settlement;
- Poly probability collection and Poly two-leg research;
- cross-market probability research;
- Alpha context and paper settlement;
- microstructure sampling, markouts, discovery, and frozen validation;
- settlement persistence and trace;
- continuous research report watchers.

The new active files are created naturally by their owning collectors. No model
or validation state is copied forward from the retired generation.

## Operator controls

- Default: archive, verify, then start every pipeline.
- `--plan-only`: print the frozen inventory without moving data or starting.
- `--archive-only`: archive and verify without starting services.
- `--config` and `--bind`: pass an alternate configuration or liquidity bind.

The successful output prints the run ID, archive directory, tarball hash, moved
file count and byte count, followed by the full-stack startup command.

## Testing

Tests use temporary repositories only and prove:

- configured formal research files, their pending companions, database sidecars,
  model/state files, rotations, and matching reports enter the inventory;
- raw feed tapes and unrelated files never enter the inventory;
- files are moved rather than truncated or deleted and retain their hashes;
- the uncompressed archive and verified tarball both remain readable;
- an injected failure rolls all moved files back and prevents startup;
- a running project process blocks the operation;
- plan-only performs no writes;
- the shell wrapper forwards config/bind arguments and launches the complete
  all-strategy research owner only after archive verification;
- script syntax, focused archive tests, launcher tests, and the complete Rust
  suite pass.

## Behavior boundary

This changes operational generation management only. It does not change Alpha
rules, pricing features, probability calculations, settlement outcomes, trace
semantics, payout assumptions, model thresholds, or paper/live registration.
