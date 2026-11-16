# Test harness (lab)

| Command | What it does |
|---|---|
| cargo xtask check | The gate before any worker_done: fmt, clippy -D warnings, unit tests, ranking suite, ui-lint, lab scenarios for touched features, perf smoke. |
| cargo xtask lab [--filter <id>] | Builds zug.exe, starts a lab instance, runs lab/scenarios/*.toml, writes target/lab/<run>/report.md, PNGs and contact-sheet.png. |
| zug.exe --lab <name> | Isolated instance: own data dir and pipe, no hotkeys, no hooks, no focus stealing, fixtures on, dry-run on. Safe next to real Raycast/Zug on Alt+Space. |
| zugctl --lab <name> open \| close | Show or hide the launcher (same as the hotkey). |
| zugctl --lab <name> type "hdr" | Type into the focused field. |
| zugctl --lab <name> key ctrl+k \| tab \| enter \| esc \| down | Send a key chord. |
| zugctl --lab <name> state --json | Query, view, selection, sections and rows (title, subtitle, tag, score breakdown), toasts. |
| zugctl --lab <name> layout --json | Element tree with bounds, text, colors, truncated/clipped flags. |
| zugctl --lab <name> shot out.png --scale 2 | PNG of the last presented frame (from our own swapchain). |
| zugctl --lab <name> perf --json | Latency and memory numbers vs Perf Budgets. |
| zugctl --lab <name> log --since 30s | Lab log incl. dry-run Win32 calls. |
| cargo xtask golden --bless <scenario> | Coordinator only: accept new golden screenshots. |

## ui-lint rules

| Rule | Fails when |
|---|---|
| text-truncated | Visible text cut with … where the element is not marked truncatable. |
| overlap | Two sibling elements' bounds intersect. |
| grid | Padding/margins not on the 4 px spacing scale. |
| contrast | Text < 4.5:1 or icons < 3:1 against the effective background. |
| baseline | Title/subtitle baselines differ across rows of the same list. |
| icon-missing | Row icon slot empty or fallback icon used for an app. |
| hit-target | Clickable element smaller than 24×24 px. |
| overflow | Content outside the window or list viewport without scroll. |
| token | Color/size not from the Design tokens (hard-coded value). |
