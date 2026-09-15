# Repository cleanup recovery manifest

Created on 2026-09-15 before removing stale branches and worktrees.

## Git bundles

Each bundle was created relative to `main` and verified with `git bundle verify`.

| Retired branch | Head | Bundle SHA-256 |
|---|---|---|
| `codex/crowd-entry-forecast` | `e2bddc89a3b535e062f36b4290b6c892b1f152ea` | `1f092ae7c26caa7307e71cb83127b3ae732475b44ec7a1ae6ca7cfde6fc7391f` |
| `codex/dynamic-path-v2` | `0dd1cc12d047fb6b88b27409b896b5f12c4f4db0` | `73e0067ad124b6e73a322c443b946ca642cfbb640779b81bbda01fe9295e8fac` |
| `codex/liquidity-factor-experiment` | `3e02d64e24c4a8fa0751149faf86c63575ffb5c3` | `89f20ebf032aa988e2f99bd7e79b30dec520a92d1b801fe4a6d8495617af5db4` |
| `codex/path-structure-live-display` | `9e8f316eb05ac28b763464476f0d3f8a2ead10d7` | `8ae6d5122a041347b9bb8495e363a0ec0f4411058b4f7e1c922935b26355b59b` |
| `codex/transformer-pricing-v1` | `0c328c895ec82de53470050924cc878b808703ce` | `b67ad40570829a4b849ca9337afa531675fd868684c96cea5d609b53d8e16bc3` |

Restore a branch inside a repository that contains this cleanup's `main` history:

```bash
git fetch artifacts/archived_worktrees/repository-cleanup-2026-09-15/git-bundles/dynamic-path-v2.bundle refs/heads/codex/dynamic-path-v2:refs/heads/codex/dynamic-path-v2
```

## Dirty worktree archives

| Worktree | Archive SHA-256 |
|---|---|
| `liquidity-wall-v2` | `778dea069e611c51667967a63f069fe201f785c70165eea2c72eeb0d0b1a3ed7` |
| `project-structure-refactor` | `9c40f139415ba144860222d7a720bec429e72abc71729fb912e2a49cf050965e` |
| `retire-alpha-e3r-r2l-sse` | `7aa0f55b0f27a8307b2e203100351b6a4ce6e5b17332baa9427f6ac52eb2bc05` |

Extract these archives into a temporary directory before inspecting or restoring them.
