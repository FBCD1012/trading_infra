# Historical documentation archive

This archive removes completed design work from the active documentation tree without deleting its evidence.

- Archive: `historical-documents.tar.gz`
- Entries: 477
- SHA-256: `88e5a74bae8eb9462f3a87e96637478089f611698b4d797fc3ef123af33fe358`
- Created: 2026-09-15

It contains the former `docs/plans/`, `docs/research/`, `docs/reports/`, and retired source-document snapshots. Operational documentation, architecture summaries, release notes, and retirement indexes remain directly readable.

Verify and inspect:

```bash
shasum -a 256 docs/archive/2026-09-15/historical-documents.tar.gz
tar -tzf docs/archive/2026-09-15/historical-documents.tar.gz
```

Restore into a temporary directory rather than over the working tree:

```bash
mkdir -p /tmp/trading-system-docs-archive
tar -xzf docs/archive/2026-09-15/historical-documents.tar.gz -C /tmp/trading-system-docs-archive
```
