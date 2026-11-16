# Needs User Action

Items that require human intervention (admin/UAC, real-Windows checks conflicting with Raycast, accounts/keys, or 3x repeated failures).

- **CORE-01 (Global launcher hotkey `Alt+Space`)**: Code + 19 state-machine/hook unit tests + `zug-oracle` (`gpt-6.1-sol`) `APPROVE` are merged on `main`. Needs one real-Windows verification with **Raycast closed** (test physical `Alt+Space` toggle and conflict detection once wired to the main app / or run a real hotkey probe, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/CORE-01.md` and run `cargo xtask spec status CORE-01 done`).
