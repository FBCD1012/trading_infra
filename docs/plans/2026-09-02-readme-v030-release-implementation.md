# README v0.3.0-research Release Implementation Plan

**Goal:** Refresh the public project guide and publish an evidence-backed research pre-release.

1. Update README version, primary launcher, joint probability, Wall V2.1, API, output paths and document links.
2. Add release notes describing architecture, joint probability, Wall V2.1, reliability changes, validation and research-only limitations.
3. Verify referenced scripts and local Markdown links.
4. Run `cargo fmt --check`, workspace check/test and relevant shell syntax checks.
5. Commit only README/release documentation, push `main`, create annotated tag and GitHub Pre-release `v0.3.0-research`.
6. Verify local `main`, `origin/main`, release target and tag resolve to the same commit.
