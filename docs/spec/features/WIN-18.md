---
id: WIN-18
title: Virtual desktops (open/close/rename/move 1–9)
area: Window management
priority: P2
phase: 2
status: done
depends_on: [SRCH-10]
crate: zug-wm
lane: muse+sol-review
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [virtual desktop, workspace]
raycast_tier: Free
---

# WIN-18 — Virtual desktops (open/close/rename/move 1–9)

## Raycast behaviour (parity target)
Open/Close/Rename Desktop 1–9 & active; Move to Desktop 1–9; Auto Close Empty Desktops.

## Our spec
Same + 'pin window to all desktops'.

## Windows API / hook
IVirtualDesktopManager (public: move/query); IVirtualDesktopManagerInternal (undocumented, build-specific COM GUIDs) for switch/create/rename

## Rust crates
winvd

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-18.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (muse-ember-1.0, feat/win-18-virtual-desktops): implemented without `winvd`. The spec's `Rust crates: winvd` is wrong for us — winvd 0.0.49 targets only build 26100.2605, while Windows 11 needs the public `IVirtualDesktopManager` (`MoveWindowToDesktop`/`GetWindowDesktopId`/`IsWindowOnCurrentVirtualDesktop`) plus build-adaptive raw-COM `IVirtualDesktopManagerInternal`/`IVirtualDesktopPinnedApps` probing ([`INTERNAL_IIDS`] in `crates/zug-wm/src/win32.rs`: 26100 `{53F5CA0B-...}`, 22631 `{A3175F2D-...}`, 22000 `{B2F925B9-...}`, Win10 `{F31574D6-...}`, service CLSID `{C5E0CDCA-...}`; pinned IID `{4CE81583-...}`). Coordinator should update the Rust crates line on review.
- Gating: every live COM path is behind `zug_platform::skip_if_dry_run` with safe RAII `ComGuard` (`CoInitializeEx`/`CoUninitialize`, never uninitializes on `RPC_E_CHANGED_MODE`). Lab/tests never touch real desktops. New gated APIs: `open/close/rename/switch/move/pin/unpin/get_id/is_on_current` in `win32.rs`; pure model `DesktopModel` (+ `auto_close_plan`/`next/prev_desktop`) in `desktops.rs`; 52 commands (`open/close/rename/switch/move 1-9` + active/next/prev, pin/unpin, auto-close) in `commands.rs` with `virtual desktop`/`workspace`/`pin` keywords, plus `ExecContext` desktop fields (`active_desktop`/`desktop_count`/`pinned_to_all`/`desktop_window_counts`). New errors `InvalidDesktop`/`InvalidDesktopName` in `errors.rs`.
- Titles use number words for Switch/Move (`Switch to Virtual Desktop One`…): a `to`+digit title can never be found — zug-search's calculator detector hijacks any `to`+digit query as currency conversion, so exact-title queries returned 0 hits. Digit forms remain in keywords/aliases (querying `switch desktop 1` still finds it). Upstream fix in zug-search would allow digit titles; out of worker scope.
- Evidence: `cargo clippy -p zug-wm -- -D warnings` clean; `cargo test -p zug-wm` 88 passed, incl. `desktops::tests::*`, `win32::tests::virtual_desktop_writes_are_dry_run_gated_and_logged`, `commands::tests::virtual_desktop_commands_log_the_expected_com_calls`, `commands::tests::every_command_is_found_by_its_name_and_keywords` (113 commands, 52 WIN-18 found by `virtual desktop`/`workspace`, pin/unpin by `pin`); `cargo xtask lab --filter win-18` passes, contact sheet `target/lab/run-4524/contact-sheet.png` (shell smoke, `lint=clean`).
- Fix review (FIX round 2-equivalent): corrected COM ABIs — per-build internal vtables with IObjectArray enumeration (slot 7 GetDesktops, not GetDesktop(index)), pinned AppId/View slots 3-8 with PinView/UnpinView via IApplicationViewCollection::GetViewForHwnd (Unsupported when unresolvable), SetName by-value HSTRING (Win10 via Internal2 slot 14) and RemoveDesktop fallback desktop (never null HWNDs), activation via CLSID_ImmersiveShell QueryService with public CLSID AA509086 (direct creation as fallback), added ExecContext::with_desktop_model/effective_* snapshot wiring with model-authoritative move/auto-close, updated lab scenario to type virtual desktop with query/visible asserts (2 tiles).
- Left for coordinator: `one real run on Windows behaves as 'Our spec'` (real `IVirtualDesktopManagerInternal`/`PinnedApps` COM incl. `QueryService` fallback if `CoCreateInstance` fails on the pinned service).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
