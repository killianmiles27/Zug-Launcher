# Needs User Action

Items that require human intervention (admin/UAC, real-Windows checks conflicting with Raycast, accounts/keys, or 3x repeated failures).

- **CORE-01 (Global launcher hotkey `Alt+Space`)**: Code + 19 state-machine/hook unit tests + `zug-oracle` (`gpt-6.1-sol`) `APPROVE` are merged on `main`. Needs one real-Windows verification with **Raycast closed** (test physical `Alt+Space` toggle and conflict detection once wired to the main app / or run a real hotkey probe, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/CORE-01.md` and run `cargo xtask spec status CORE-01 done`).

- **SRCH-07 (Per-command hotkeys — hold-to-show & double-tap)**: Code + conflict detection + 7 state-machine/dry-run unit tests merged on `main` (`crates/zug-search/src/hotkeys.rs`). Needs one real-Windows verification with **Raycast closed** (once per-command hotkeys are bound on desktop, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/SRCH-07.md` and run `cargo xtask spec status SRCH-07 done`).

- **WINT-04 (Hyper Key — CapsLock tap vs Ctrl+Alt+Shift+Win+key)**: Code + 10 state-machine unit tests + Office shortcut suppression merged on `main` (`crates/zug-win/src/hyper.rs`). Needs one real-Windows verification with **Raycast closed** (test physical `CapsLock` hold+chord and quick-tap, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/WINT-04.md` and run `cargo xtask spec status WINT-04 done`).

- **WIN-01..07, WIN-17 (Window management halves/thirds/quarters/sixths/center/fullscreen + fuzzy switcher)**: Code + 41 unit tests + dry-run `SetWindowPos`/`ShowWindow` verification merged on `main` (`crates/zug-wm/**`). Currently `in-review` pending one real-Windows non-lab desktop check (`Move Window Left/Right`, `Restore`, `Switch Windows`), after which tick `one real run on Windows behaves as 'Our spec'` in each `WIN-*.md` and mark `done`.