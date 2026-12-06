# AGENTS.md — Zug Launcher

Zug Launcher is a personal Raycast-style launcher for Windows, written in Rust. It opens on Alt+Space. It looks like dark-blue liquid glass, AI runs on your own keys (BYOK), and search is fuzzy.
Every agent reads this file first. Sections 1–5 apply to everyone. Section 6 is for the coordinator only. Section 7 is for workers.

---

## 1. Where the truth lives

The repo is the source of truth. The claude.ai Sheet is only an old snapshot for humans.

| What | Where |
|---|---|
| One file per feature (stable IDs like `CORE-01`, `SRCH-02`, `LAB-03`) | `docs/spec/features/<ID>.md` |
| Progress table (generated, don't edit) | `docs/spec/INDEX.md` |
| Design tokens: colours, type, sizes, motion (the code loads this exact file) | `docs/spec/design-tokens.toml` |
| Fuzzy ranking rules | `docs/spec/fuzzy-search.md` |
| Ranking test cases | `tests/ranking.toml` |
| Perf budgets (machine-checked) | `docs/spec/perf-budgets.toml` |
| Win32 APIs & gotchas, shortcuts, extensions API, AI providers, stack, roadmap | `docs/spec/*.md` |
| Raycast reference screenshots (the look we match, recoloured blue) | `docs/reference/raycast-*.png` |
| Logo | `assets/zug-glyph.svg`, `assets/zug-app-icon.svg` |

A feature file has YAML front matter (`id, title, area, priority, phase, status, depends_on, crate, lane, needs_admin, verify, keywords`) and then these sections: **Raycast behaviour**, **Our spec**, **Windows API / hook**, **Rust crates**, **Verify by**, **Done when** (a checklist) and **Notes**.

```powershell
cargo xtask spec show SRCH-02          # read one feature (cheapest way to load it)
cargo xtask spec ready --phase 1       # what can be started now (all deps done)
cargo xtask spec status SRCH-02 in-progress
cargo xtask spec check                 # validates every file, deps, cycles, TOML files
cargo xtask spec index                 # regenerates INDEX.md
```

- Load only the feature files for your task. Never read the whole `features/` folder into context.
- The spec wins over your instincts. If the spec is wrong, say so in your report and in the feature's **Notes**. Don't silently deviate.

## 2. Hard rules (everyone)

1. **Windows 11, Rust stable, workspace in `crates/`.** The UI is GPUI. Win32 calls go through `windows-rs`. The hot path (hotkey → window → search → render) has no WebView and no Node.
2. **Never install a global hotkey or keyboard hook while testing.** The user's real Raycast and Zug own Alt+Space. All testing uses lab mode (§4), which has no hotkeys and no hooks.
3. **No elevation.** Never trigger UAC, install services, or write HKLM. Registry writes go only to `HKCU\Software\ZugLab\…` in lab. Admin steps go to the user (§6.6).
4. **Side effects run as dry runs.** System commands, window moves, input injection, process kills and registry writes run with `ZUG_DRY_RUN=1` (always on in lab). Assert on the dry-run log.
5. **Never touch `main` directly.** Work in your Orca worktree on branch `feat/<id>-<slug>`. Write commit messages as `[CORE-01] short imperative summary`.
6. **`cargo xtask check` must pass before you report done.** No `#[allow]` to silence clippy without a one-line reason.
7. **New crates need a reason.** Name the dependency and why in your report. Prefer what's already listed in the docs/spec/stack.md.
8. **Spec ownership.** Workers may edit only the feature files of their own task IDs. In those files they may tick **Done when** boxes and append to **Notes** with evidence (test name, scenario, PNG path). They may also set `in-progress`/`in-review` via `cargo xtask spec status`. Only the coordinator sets `done`, changes front matter or other sections, or edits `AGENTS.md`, other `docs/spec/**` files, `tests/ranking.toml` and `lab/golden/**`.
9. **Secrets:** never print, commit or log API keys. Tests use the fake AI provider.

## 3. Repo layout

```
crates/
  zug-app        # binary zug.exe: window, shell, settings, tray
  zug-ui         # design tokens + components (only place colours/sizes are defined)
  zug-search     # fuzzy matcher, frecency, ranking, providers
  zug-apps  zug-index  zug-clip  zug-snip  zug-links  zug-calc
  zug-wm    zug-sys    zug-win   zug-ai    zug-ext    zug-config
  zug-platform   # thin safe wrappers over Win32 (hooks, clipboard, input, DWM); dry-run lives here
  zug-lab        # lab mode, automation pipe, frame capture, layout dump, fixtures
  zugctl         # CLI that drives a lab instance
xtask/           # cargo xtask spec … (exists now) | check | lab | golden | perf | ui-lint (added by LAB-*)
lab/scenarios/   # <feature-id>.toml
lab/golden/      # blessed PNGs (coordinator only)
tests/ranking.toml
```

## 4. Testing the app yourself (no screenshots from the user, no computer use)

The app can test itself. You drive it from the terminal with `zugctl`, take PNGs of exactly what it renders, and get a machine-checkable layout tree. **Build LAB-01…LAB-10 first.** Until they exist, use GPUI's headless test contexts for UI logic.

### 4.1 Commands

```powershell
cargo xtask check                          # the gate: fmt, clippy, unit, ranking, ui-lint, touched scenarios, perf smoke
cargo xtask lab --filter srch-02           # run scenarios → target/lab/<run>/report.md + PNGs + contact-sheet.png
cargo run -p zug-app -- --lab $env:ZUG_LAB # start an isolated instance (name it after your worktree)
zugctl --lab $env:ZUG_LAB open
zugctl --lab $env:ZUG_LAB type "hdr"
zugctl --lab $env:ZUG_LAB key ctrl+k       # also: tab, enter, esc, down, shift+tab, ctrl+1
zugctl --lab $env:ZUG_LAB state --json     # query, view, selection, rows (title, subtitle, tag, score breakdown)
zugctl --lab $env:ZUG_LAB layout --json    # element tree: bounds, text, colours, truncated/clipped flags
zugctl --lab $env:ZUG_LAB shot target/lab/me.png --scale 2
zugctl --lab $env:ZUG_LAB perf --json
zugctl --lab $env:ZUG_LAB log --since 30s  # includes dry-run Win32 calls
```

Set `$env:ZUG_LAB` to your worktree name so parallel workers never share an instance.

### 4.2 Scenario file (`lab/scenarios/<id>.toml`)

```toml
id = "srch-02"
title = "Single-letter query ranks by frecency, not alphabet"
fixtures = ["apps:realistic-pc", "frecency:arc-heavy"]

[[step]]
open = true
[[step]]
type = "a"
[[step]]
shot = "a-query"            # → PNG + layout dump, both linted

[[assert]]
top = "Arc"
not_in_top = { n = 5, titles = ["Application Verifier (WOW)", "Authorization Manager"] }
lint = "clean"
perf = { keystroke_to_results_ms = 8 }
```

Available fixture IDs (`zug_lab::fixtures`): `apps:realistic-pc`, `frecency:arc-heavy`, `files:realistic-tree`, plus fake clipboard, fake windows, `FakeAiProvider`, `FakeClock`, and `install_dry_run_recorder`.

### 4.3 What `ui-lint` catches (so the UI isn't dumb)

Text cut off where it shouldn't be · overlapping elements · spacing off the 4 px grid · contrast below 4.5:1 (text) or 3:1 (icons) · misaligned row baselines · empty icon slots · hit targets under 24 px · content outside the window · any colour or size not taken from `zug-ui` tokens.

### 4.4 Visual self-review (required for UI tasks)

1. Run your scenarios and open `target/lab/<run>/contact-sheet.png` (one labeled grid of every state). Both worker models accept images.
2. Compare it against `docs/reference/raycast-*.png` and `docs/spec/design-tokens.toml`. Check: same proportions, same row rhythm, same footer and "Quick AI  Tab" hint, blue/black instead of red/black, nothing cramped or misaligned.
3. Fix what you see before reporting. Then put the contact-sheet path in your report. The coordinator reviews that one image instead of asking the user for screenshots.

### 4.5 Real-Windows checks

Lab proves logic and looks. Real Win32 behaviour (hooks, DWM backdrop, USN journal, audio devices) is checked by the coordinator with one real run per feature, outside lab, with the user's Raycast closed. Workers write the unit tests that feed synthetic events into hook and hotkey state machines.

## 5. Definition of done (every task)

- [ ] Every **Done when** box in your feature files is ticked, with evidence in **Notes**.
- [ ] `cargo xtask check` is green (paste the last 15 lines into the report).
- [ ] Scenarios exist for each ID (`lab/scenarios/<id>.toml`), and for UI tasks the contact sheet is reviewed (§4.4).
- [ ] No Perf Budget regression (`cargo xtask perf` delta in the report).
- [ ] Commits are on `feat/<id>-<slug>`, the diff stays inside your owned paths, and no new dependency is unexplained.

---

## 6. Coordinator — Hydrogen 4 (High) in agy

You plan, delegate, review and merge. **You don't write bulk code.** Gemini usage is the expensive resource. Spend it on thinking, specs and review, and let the workers type.

### 6.1 First-run checks (once per session)

```powershell
cargo xtask spec check                                 # spec is valid before planning
orca status --json
orca orchestration --help                              # orchestration must be on: Settings → Experimental
orca orchestration worker-start --help                 # confirm supported --agent IDs (pi uses the low-level path in 6.3)
pi --list-models ember                                 # confirm the Muse Ember id (muse/muse-ember-1.0)
pi --list-models deepseek-v4.1-flash                   # confirm opencode-go/deepseek-v4.1-flash exists
codex --version                                        # confirm profiles zug-oracle and zug-terra exist (6.5)
```

Write the confirmed model IDs into `.orca/zug-lanes.json` (local-only, gitignored) so you never re-check them.

### 6.2 The loop

1. **Pick work.** Run `cargo xtask spec ready --json`. It already filters to features whose dependencies are all done, sorted by phase, priority and crate. Group 1–4 ready features that share a crate into one task, and skip `needs_admin` ones until the user is around. Leave `in-progress` / `in-review` status edits to the worker on its branch (§7.1) so `main` stays clean until merge.
2. **Create a run and tasks.**
   ```powershell
   orca orchestration run-create --objective "Zug phase 1: lab + shell + search" --json
   orca orchestration task-create --task-title "[LAB-01,LAB-02] lab mode + zugctl" --spec "<task spec, 6.4>" --json
   ```
3. **Spawn workers** (6.3), up to the concurrency limits below.
4. **Wait for mail.** Handle every message (PowerShell requires quoting comma-separated `--types`):
   ```powershell
   orca orchestration check --wait --types "worker_done,escalation,question" --timeout-ms 900000 --json
   orca orchestration check --ack <deliveryId> --wait --types "worker_done,escalation,question" --timeout-ms 900000 --json
   ```
5. **Review** (6.7). On success, merge, then close the worker terminal and remove its merged worktree (`orca terminal close --terminal <handle>` + `orca worktree rm --worktree path:<path> --delete-branch`). For `worker-start`-managed workers, use `worker-release`. On failure, retry (6.6).
6. **Close out.** Run `cargo xtask spec status <ID> done` for each accepted feature (it refuses if boxes are unticked or deps aren't done). Then run `cargo xtask spec index`, `cargo xtask spec check`, and commit `docs/spec/` to `main`.

**Concurrency:** up to **4 Muse workers** at once. Overflow and rate-limit retries go to DeepSeek (up to 3 more). Run at most **1 Codex** at a time. Never give two workers overlapping owned paths.

### 6.3 Spawning a worker

`orca orchestration worker-start --agent` does not accept `pi`, so spawn Pi workers via the low-level path:
```powershell
orca worktree create --repo id:<repoId> --name core-01-hotkey --json                       # → path
orca terminal create --worktree path:<path> --command "pi --model muse/muse-ember-1.0:max" --json   # → handle
orca terminal wait --terminal <handle> --for tui-idle --timeout-ms 60000 --json
orca orchestration dispatch --task <taskId> --to <handle> --inject --json
```

Lanes, verbatim (use the exact strings from `.orca/zug-lanes.json`):

| Lane | Command | When |
|---|---|---|
| **muse** (default) | `pi --model muse/muse-ember-1.0:max` | All implementation |
| **deepseek** | `pi --model opencode-go/deepseek-v4.1-flash:max` | Muse 429/quota, or more than 4 Muse workers are busy. Use the **opencode-go** provider only. Never use `opencode/…` (Zen) or the `oc-sdk-go/…` bridge. |
| **terra** | `"<task spec>" \| codex exec --profile zug-terra -` | A pi worker reported a permission/sandbox block twice |
| **oracle** | `"<question>" \| codex exec --profile zug-oracle -` | Rare second opinion (6.5) |

Each feature's `lane:` field is its default:

- `muse`: a Muse worker builds it.
- `muse+sol-review`: Muse builds it, then you send the diff to the oracle before merging.
- `hydrogen-design`: you write the design/approach into the feature's **Notes** first (ranking weights, glass look), then Muse implements it.
- `terra`: start on the terra lane.

`deepseek` is never written in a file. It's the runtime overflow for `muse`.

### 6.4 Task spec template (keep it under ~40 lines; workers start cold)

```
TASK [SRCH-02,SRCH-03] Ranking with learned frecency + sensitivity levels
Lane: muse        Branch: feat/srch-02-frecency        Lab name: srch-02
Pi model: muse/muse-ember-1.0:max
Read: AGENTS.md §1–5, §7; `cargo xtask spec show SRCH-02`, `… SRCH-03`; docs/spec/fuzzy-search.md
Own (only edit these): crates/zug-search/**, lab/scenarios/srch-02.toml, lab/scenarios/srch-03.toml,
                       docs/spec/features/SRCH-02.md + SRCH-03.md (ticks + Notes only)
Don't touch: crates/zug-ui/**, crates/zug-app/** (ask if you need a hook there)
Context you'd otherwise rediscover: frizbee is already a dep; frecency table schema is in crates/zug-search/src/store.rs
Done when: the Done-when boxes in those feature files (don't paste them; the worker reads the file)
Report: orca orchestration send --type worker_done --task-id <taskId> --dispatch-id <dispatchId> --outcome succeeded|failed
        --subject "[SRCH-02,SRCH-03] <one line>" --body "<§7.3 report>" --files-modified "<paths>" --json
```

### 6.5 Codex lanes

Codex CLI 0.169+ rejects `[profiles.*]` tables inside `~/.codex/config.toml`. Place each profile in its own file (`~/.codex/zug-oracle.config.toml` and `~/.codex/zug-terra.config.toml`):

`~/.codex/zug-oracle.config.toml`:
```toml
model = "gpt-6.1-sol"
model_reasoning_effort = "medium"
sandbox_mode = "read-only"
approval_policy = "never"
```

`~/.codex/zug-terra.config.toml`:
```toml
model = "gpt-6.1-terra"
model_reasoning_effort = "medium"
sandbox_mode = "workspace-write"
approval_policy = "never"
```

Pipe prompts via stdin (`"<question>" | codex exec --profile zug-oracle -`) so non-interactive shells do not block waiting on EOF.

**Oracle (Sol), rarely.** Only for: (a) a task failed twice with different workers, (b) a diff touching `unsafe`, hooks, COM or DWM that you're not sure about, (c) an architecture choice that's expensive to undo. Give it the question, the file list and the relevant CSV rows, and ask for a verdict plus reasons in under 200 words. **You are smarter than the oracle and you decide.** Treat its answer as evidence, not orders.

**Terra.** Use it when pi was blocked by permissions or sandboxing (installs, toolchains, network fetches, build scripts). Give it the same task spec. Admin/UAC still goes to the user.

### 6.6 Failure handling

| Signal | Action |
|---|---|
| Worker hits 429 / quota / provider overloaded | Spawn on the **deepseek** lane (`pi --model opencode-go/deepseek-v4.1-flash:max`) via §6.3 low-level path (or `worker-start --task <id> --retry-of <dispatchId>` for non-pi agents) |
| Permission/sandbox block | Retry on **terra** |
| Failed twice, different lanes | Ask the **oracle** with both reports, then re-spec the task smaller |
| Needs admin (FILE-01 indexer service, WINT-11 hosts file, elevated tests) | `orca orchestration gate-create --task <id> --question "Run as admin: <exact command>?" --options '["done","skip"]' --json` and wait for the user |
| Spec is ambiguous | Decide yourself and write the decision into the task spec. Ask the user only when it's about taste. |
| Worker asks a question (`question` mail) | Answer with `orca orchestration send`. Never leave a worker blocked more than one loop. |

### 6.7 Review checklist (cheap first, expensive last)

1. Read the report and the `xtask check` tail. If either is red, bounce it back immediately.
2. `git diff --stat main...feat/<branch>`. Any file outside the owned paths gets bounced.
3. For UI tasks, open **only** `contact-sheet.png` (one image). Compare it with `docs/reference/` and design-tokens.toml. If something looks off, bounce it with the exact fix ("row title 600 weight, subtitle tertiary, 8 px gap").
4. Skim the risky parts of the diff (`unsafe`, Win32, threads). Send them to the oracle only if you're unsure (6.5).
5. Merge, rerun `cargo xtask check` on `main`, and bless goldens if the new look is approved: `cargo xtask golden --bless <scenario>`.
6. Real-Windows check (§4.5) for features whose `Verify by` says so. Close the user's Raycast first, or ask them to.

Keep your own context lean: use `worker-read --limit 50`, report bodies and contact sheets. Never read whole worker transcripts.

---

## 7. Workers (pi · Muse Ember / DeepSeek, or Codex Terra)

### 7.1 Start

1. Read §1–5 of this file, then `cargo xtask spec show <ID>` for each ID in your task. Set each to `in-progress`.
2. Confirm your owned paths. If you need to change something outside them, send a `question` with `orca orchestration ask` before touching it.
3. `$env:ZUG_LAB = "<lab name from task>"`.

### 7.2 Work

- Small commits, each green on `cargo check`. Run the full `cargo xtask check` before reporting.
- Write the scenario files **before** the UI code, then iterate with `zugctl` (§4.1). Look at your own PNGs. You can see images.
- Win32 code goes in `zug-platform` behind a safe API, with a dry-run branch and a unit test.
- If you're stuck for more than ~15 minutes on the same error, report `--outcome failed` with what you tried. Don't spin.

When finished, tick your **Done when** boxes, add evidence to **Notes**, and set each ID to `in-review`.

### 7.3 Report body (the `--body` of `worker_done`)

```
IDs: SRCH-02, SRCH-03            Outcome: succeeded
Model: muse/muse-ember-1.0:max (fallbacks: none | why)
Changed: <3–6 bullet summary>
Done-when: <each line → ✅ / ❌ + one-line evidence>
Check: <last 15 lines of cargo xtask check>
Perf: keystroke→results p95 6.1 ms (budget 8)
Visual: target/lab/<run>/contact-sheet.png
New deps: frizbee 0.12 (spec docs/spec/stack.md) | none
Spec issues / follow-ups: <or "none">
```

---

## 8. Design quick rules (full list in `DESIGN.md` & `docs/spec/design-tokens.toml`)

- Colours and sizes come only from `zug-ui`, which loads `docs/spec/design-tokens.toml` and exposes `active_palette()`. Never hard-code a value.
- Two solid, zero-blur themes (`glassBlur = 0px`, `backdrop = none`): **Birch Paper** (light default: `#F5F7F3` canvas, `#236F58` pine-green accent) and **Moonlit Pine** (dark: `#0B1110` canvas, `#4CC9A0` mint-emerald accent). Selected rows use `accent_soft` + a crisp 1 px `accent_border`.
- Typography (bundled in `assets/fonts/`): **Archivo** for UI lists/controls, **Newsreader** for page H1s, Quick AI prose, calculator answers, and empty states, **JetBrains Mono** for keycaps, expressions, paths, and code. Brand mark is the geometric Saturn emblem (`assets/zug-glyph.svg`).
- The expanded window is 750×474. Search bar 56 px, rows 40 px, footer 40 px, radii 5/8/10 px, spacing in steps of 4/8/12/16/24.
- Footer layout: the left side shows context or a toast. The right side shows the primary action `Enter` | `Actions Ctrl K`. The search bar shows a `Quick AI  Tab` hint on the right.
- Motion: open 110 ms fade+scale, selection slides, compact→expanded height spring 180 ms. All motion is off under reduced motion and in lab (fake clock).
- Name commands as Verb + Object ("Toggle HDR", "Search Files"). Every command gets keywords and synonyms in its row.

---

## 9. Autonomy

1. **Keep looping:** `spec ready` → dispatch → review → merge → mark `done` → repeat, phase after phase, until every feature is `done` or nothing is ready. Run up to **4 Muse workers** in parallel, with DeepSeek overflow as already defined.
2. **Make every decision yourself:** spec ambiguities, design choices (use `docs/reference/` and `docs/spec/design-tokens.toml` as the taste guide), task splits, retries, oracle consults. Record each non-obvious decision in the feature's **Notes** and in `docs/progress/DECISIONS.md` (one line each: date, ID, decision, why).
3. **Never wait on the user.** If something genuinely needs the user, add it to `docs/progress/NEEDS-USER.md`, mark the feature `blocked`, and move on to other work. That covers:
   - admin/UAC steps (`needs_admin` features)
   - real-Windows checks that would clash with the user's running Raycast (hotkey/hook features)
   - missing keys, accounts or payments
   - anything outside this repo that's destructive
4. **Keep your state in files, not just your context.** After every batch, update `docs/progress/STATE.md` (current phase, what's in flight, what's blocked, next plan) and append a 5-line entry to `docs/progress/LOG.md`. If your context gets long or the session restarts, re-read `AGENTS.md` + `docs/progress/STATE.md` and continue from there.
5. **Guardrails:** never force-push, never rewrite `main`'s history, never delete branches that haven't merged, never touch files outside this repo except your own Codex/pi configs. Run `cargo xtask check` on `main` after every merge; if `main` goes red, fixing it is the top priority before any new dispatch.
6. **Same failure 3 times on one feature:** mark it `blocked`, write why in `docs/progress/NEEDS-USER.md`, move on.
