# Alpha Event-Contract Semantics Design

## Goal

Keep every existing Alpha matcher, but make its reported expectancy and terminal plan consistent with a fixed ten-minute event contract paying `+0.8R/-1R`.

## Design

- Alpha metadata stores only the reference win-rate prior. Reference EV is always derived through `EventContractPayoff::standard()` so win rate and EV cannot diverge.
- Kline and liquidity heuristics remain useful for candidate ranking, but they do not mutate the reported reference win rate or EV. They adjust only the research ranking score.
- Runtime output labels the numbers as reference prior / research ranking rather than empirical performance.
- Alpha context and paper CSV rows carry `reference-prior-fixed-payoff-v1`; restored legacy pending rows carry `legacy-heuristic-v0`, so the two meanings cannot be silently mixed.
- The terminal plan describes entry reference and fixed expiry. It does not display stop-loss or take-profit levels for the event contract.
- Fixed-horizon paper settlement and all existing rule matchers remain unchanged.

## Verification

- Every rule's reference EV must equal `1.8 * win_rate - 1`.
- Liquidity confirmation may change rank score but must preserve reported reference win rate and EV.
- Event-contract display must not contain stop-loss or take-profit wording.
- A header change must rotate incompatible active Alpha research CSVs before writing the new expectancy semantics.
- Focused Alpha/display tests and the full Rust suite must pass.
