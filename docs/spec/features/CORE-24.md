---
id: CORE-24
title: Diagnostics panel
area: Core shell
priority: P2
phase: 5
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [debug, logs]
raycast_tier: Free
---

# CORE-24 — Diagnostics panel

## Raycast behaviour (parity target)
Settings > About diagnostics (e.g. Sticky Keys warning).

## Our spec
Shows: hotkey owner conflicts, hook health, index stats, memory per process, log tail, 'copy debug report'.

## Windows API / hook
-

## Rust crates
tracing, tracing-appender

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-24.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-app/src/diagnostics.rs`: `describe_hotkey_conflict`
(1409 + usual owners), read-only `hook_health` (hotkey/hook allowances,
lab/dry-run, Start-Menu policy status — never installs anything),
`index_stats` (317-item catalog, favorites, display budget),
`process_memory_bytes` (`GetProcessMemoryInfo`: working set + private),
bounded ring buffer `LogTail` (200 lines) + `global_log`, deterministic
`redact` (secret `key=value`/`key: value` pairs, `Bearer …`, `sk-…`
shapes; idempotent), `build_debug_report`/`copy_debug_report`
(redacted by construction, env *presence* only, never values),
`about_lines`. Wired into the Settings About pane (`settings_pane` +
`diagnostics_panel`, token-pure single-line facts) and verified on a
live lab run: `about-diagnostics.png` shows "Hotkeys: false allowed…
/ Catalog: 317 items… / Memory: 70 MB… / Copy Debug Report: 719 bytes".
Supporting wiring (in-scope, needed to reach the panel): `settings:<page>`
deep-link rows (`OpenSettingsPage` reaction) + `settings:about` scenario
entry. 9 unit tests (redact shapes + idempotence, ring eviction,
no-secret-in-report, no-env-values, health coherence, memory query can
report real numbers or cleanly return `None`). Scenario:
`lab/scenarios/core-24.toml` (hdr search, `action = "settings:about"`,
shot; keystroke 5.4 ms ≤ 8). Contact sheet:
`target/lab/run-1768/contact-sheet.png`. No golden bless: the About pane
adds lab-only facts (hotkeys/hooks false in lab).
