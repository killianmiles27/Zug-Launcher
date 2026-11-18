# Needs User Action

Items that require human intervention (admin/UAC, real-Windows checks conflicting with Raycast, accounts/keys, or 3x repeated failures).

## Option A desktop acceptance checklist (2026-11-18)

These are user-run checks, not automated test results. Leave the affected feature boxes and statuses unchanged until the checks succeed. Keep the deferred visual polish pass separate.

### Elevated PowerShell: FILE-01 indexer

Run from an **Administrator PowerShell** after the debug binaries have been rebuilt:

```powershell
Set-Location 'C:\Users\Thepr\orca\Zug-Launcher'
Remove-Item Env:ZUG_LAB, Env:ZUG_DRY_RUN -ErrorAction SilentlyContinue
# Real MFT scan, without --allow-fallback: require source=mft and elapsed_ms < 3000.
& .\target\debug\zug-indexer.exe --scan-once --volume C: --db "$env:TEMP\zug-user-mft-check.db"
# Inspect before installing; if the service already exists, keep its configuration.
sc.exe query zug-indexer
$serviceQueryExit = $LASTEXITCODE
if ($serviceQueryExit -eq 1060) {
    sc.exe create zug-indexer binPath= '"C:\Users\Thepr\orca\Zug-Launcher\target\debug\zug-indexer.exe" --service --volume C:' start= auto obj= LocalSystem
    if ($LASTEXITCODE -ne 0) { throw 'Service creation failed' }
} elseif ($serviceQueryExit -ne 0) {
    throw "Service query failed: $serviceQueryExit"
}
sc.exe qc zug-indexer
sc.exe start zug-indexer
sc.exe query zug-indexer
```

Require `RUNNING`. In standard-user Zug, search for a file outside Desktop/Documents/Downloads (for example a known file under `C:\Windows\System32`) to prove the named-pipe service path rather than the fallback walker. Create, rename, and delete a disposable file and verify Search Files tracks each change. Stop/start the service with `sc.exe stop zug-indexer` / `sc.exe start zug-indexer`; require a prompt transition to `STOPPED`, then `RUNNING`, including when no pipe client is connected. Reboot at a convenient time, verify the auto-start service and repeat a search/change check. Record MFT timing and USN/reboot results before marking FILE-01 and its dependents done. If an existing service uses a different binary, inspect its path and deliberately update that configuration before claiming these rebuilt binaries were tested.

### Elevated editor: WINT-11 hosts block

Start a focus session with test domains, inspect the staged file (`$env:ZUG_FOCUS_HOSTS`, or `$env:TEMP\zug-focus-hosts` when unset), and back up `%SystemRoot%\System32\drivers\etc\hosts`. In an elevated editor, merge **only** the generated `# >>> ZUG-FOCUS-BEGIN` through `# <<< ZUG-FOCUS-END` section into the real hosts file, preserving all unrelated entries. Run `ipconfig /flushdns`, verify the chosen test domains are blocked, then remove only that marker section and flush DNS again to verify restoration. Zug deliberately refuses to write the live hosts file; this remains a manual user step. Do not overwrite the real hosts file with the staging file.

### Standard-user PowerShell: Raycast closed

Close Raycast and any older Zug instance yourself before starting the rebuilt launcher; use a **non-elevated** PowerShell so clipboard paste is tested at the usual integrity level:

```powershell
Set-Location 'C:\Users\Thepr\orca\Zug-Launcher'
Remove-Item Env:ZUG_LAB, Env:ZUG_DRY_RUN -ErrorAction SilentlyContinue
& .\target\debug\zug.exe
```

1. **Clipboard capture / paste:** copy distinct plain text from two apps; open Clipboard History and verify a single entry per copy with correct source attribution. Paste an older entry into a disposable Notepad document; require the selected text, restored previous clipboard after the paste delay, and no new history entry for Zug's own write/restore. Repeat two pastes promptly. Move focus during a paste and confirm no text is injected into the wrong window; a failed/UIPI-blocked paste must report an error and attempt clipboard restoration. Do not use real secrets for privacy checks.
2. **CLIP-12:** enable Replace Win+V; press Win+V and require Zug Clipboard History with OS history suppressed. Disable it and require ordinary Windows behavior.
3. **CORE-02:** enable Replace Start Menu; tap left/right Win and the Copilot key if present. Require one Zug activation and no duplicate Start menu; Win chords must still work. Disable afterward.
4. **SRCH-07:** verify default Ctrl+Alt+Shift+C/F/A/S routes to Clipboard History / Search Files / Quick AI / Settings. Test a configured hold-to-show binding (show after threshold, hide on release, including release before the UI catches up), a modifier double-tap binding, conflicting chords, and a config edit reload. Keep Alt+Space available to the launcher.
5. **WINT-04:** enable Hyper Key; quick-tap CapsLock and hold CapsLock plus another key. Check tap behavior, Ctrl+Alt+Shift+Win chord behavior, release cleanup, and absence of unintended Office shortcuts. Disable afterward.
6. **SNIP-01:** enable snippets and type a disposable configured keyword in Notepad; require physical expansion. Repeat in a password field and require suppression. Disable afterward.
7. **CORE-15:** enable Game Mode, foreground a game/fullscreen window and require launcher hotkeys paused; leave it and require hotkeys resume.
8. **File search / window commands:** type rapidly in Search Files; require responsive input, newest-query results, and no stale row opening while pending. Verify Move Window Left/Right, Restore, and Switch Windows target the previous app, never Zug or an unrelated window.

The remaining WIN/SYS groups below also need their documented real-hardware checks. No elevated check, hook installation, or live desktop acceptance is implied by the automated lab gate.

- **UI Visual Polish Pass (Deferred — User Request)**: User verified live desktop functionality (`Alt+Space`, Quick AI `Tab`, basic search/WM/SYS) on 2026-11-17 and noted `"we def have to do another ui pass another time"` to tighten visual parity with `docs/reference/raycast-*.png`. Keep `CORE-01` done and schedule a focused UI pass separately.

- **SRCH-07 (Per-command hotkeys — hold-to-show & double-tap)**: Code + conflict detection + 7 state-machine/dry-run unit tests merged on `main` (`crates/zug-search/src/hotkeys.rs`). Needs one real-Windows verification with **Raycast closed** (once per-command hotkeys are bound on desktop, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/SRCH-07.md` and run `cargo xtask spec status SRCH-07 done`).

- **WINT-04 (Hyper Key — CapsLock tap vs Ctrl+Alt+Shift+Win+key)**: Code + 10 state-machine unit tests + Office shortcut suppression merged on `main` (`crates/zug-win/src/hyper.rs`). Needs one real-Windows verification with **Raycast closed** (test physical `CapsLock` hold+chord and quick-tap, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/WINT-04.md` and run `cargo xtask spec status WINT-04 done`).

- **WIN-01..07, WIN-17 (Window management halves/thirds/quarters/sixths/center/fullscreen + fuzzy switcher)**: Code + 41 unit tests + dry-run `SetWindowPos`/`ShowWindow` verification merged on `main` (`crates/zug-wm/**`). Currently `in-review` pending one real-Windows non-lab desktop check (`Move Window Left/Right`, `Restore`, `Switch Windows`), after which tick `one real run on Windows behaves as 'Our spec'` in each `WIN-*.md` and mark `done`.

- **WIN-08..16, WIN-19 (Window edges, multi-display, exact/grid, gaps, custom/layouts, minimize/cycle, topmost/opacity)**: Code + 76 `zug-wm` unit tests + dry-run `SetWindowPos`/`ShowWindow`/`SetForegroundWindow`/`SetLayeredWindowAttributes` logs + 10 scenarios merged on `main` (`crates/zug-wm/**`). Currently `in-review` pending one real-Windows desktop check, after which tick `one real run on Windows behaves as 'Our spec'` in `WIN-08..16,19.md` and mark `done`.

- **WIN-18 (Virtual desktops 1-9, open/close/rename/switch/move + PinWindow/UnpinView + Auto Close Empty Desktops)**: Code (`desktops.rs` `DesktopModel` + per-build vtable `win32.rs` with `IServiceProvider::QueryService`, build-specific `IVirtualDesktop` IIDs in `IObjectArray`, `HSTRING` `SetName`, `RemoveDesktop` fallback, `PinView`/`UnpinView` via `IApplicationViewCollection`, live `desktop_snapshot_gated` + `execute_session`) + 88 `zug-wm` unit tests + `win-18` scenario merged on `main`. Currently `in-review` pending one safe real-Windows virtual-desktop check, after which tick `one real run on Windows behaves as 'Our spec'` in `WIN-18.md` and mark `done`.

- **SYS-01..08 (Built-in Windows system commands: Lock, Sleep, Hibernate, Restart/Shut Down/Log Out, Sleep Displays, Screen Saver, Energy Saver, Media SMTC)**: Code + 13 unit tests + Enter-to-confirm guard + dry-run Win32/WinRT logs + 8 scenarios (`run-24788`) merged on `main` (`crates/zug-sys/**`). Currently `in-review` pending one safe real-Windows verification pass (e.g., Lock / Sleep Displays / Media), after which tick `one real run on Windows behaves as 'Our spec'` in `SYS-01..08.md` and mark `done`.
- **SYS-09..15 (Audio Volume/Mixer/Input-Output Switch, Mic/Cam Mute, Show Desktop, Dark/Light/Auto Dark)**: Code + 35 unit tests (`zug-sys`) + 7 scenarios (`sys-09..15`) + `zug-oracle`-audited `IPolicyConfig` (`F8679F50-850A-41CF-9C72-430F290290C8`, slot-13 `SetDefaultEndpoint`, `IMMDevice::Activate`, `ComGuard` RAII) merged on `main`. Currently `in-review` pending one real-Windows verification run (volume presets, per-app mixer, device switch, mic/camera mute, Win+D / tray restore, dark/light theme), after which tick `one real run on Windows behaves as 'Our spec'` in `SYS-09..15.md` and mark `done`.
- **CORE-02 (Replace Start Menu — bare Win key tap + Copilot key)**: Code + 21 unit tests (tap, <300 ms boundary, repeats, chords, `LLKHF_INJECTED` `VK 0xE8`, AltGr, `Win+Shift+F23` + `LCtrl+LWin+F23` Copilot chord, lab-suppression) audited by `zug-oracle` (`gpt-6.1-sol`) and merged on `main` (`crates/zug-app/src/start_menu.rs`). Marked `blocked` pending one safe real-Windows test with **Raycast closed** (toggle on, tap LWin/RWin, confirm Start menu suppressed without double-triggering).
- **CLIP-12 (Replace Win+V)**: Code + 17 unit tests (`crates/zug-clip/src/winv.rs`: `WinVStateMachine`, taps/chords/repeats/`LLKHF_INJECTED`/AltGr, dry-run `WH_KEYBOARD_LL` lab non-install) + `lab/scenarios/clip-12.toml` merged on `main`. Marked `blocked` pending one safe real-Windows test with **Raycast closed** (toggle on, press `Win+V`, confirm OS clipboard history suppressed and Zug Clipboard History opens).

- **SYS-16..22 (HDR, Night Light, Monitor Brightness DDC/CI, Recycle Bin, Eject Disks, Explorer Hidden/Extensions, Hide/Quit All Apps)**: Code + 59 `zug-sys` unit tests + 7 scenarios (`sys-16..22`) + `zug-oracle`-audited `brightness.rs` (`PHYSICAL_MONITOR` 264-byte ABI, 5-arg `GetVCPFeatureAndVCPFeatureReply`), `nightlight.rs` (Bond varint/timestamp bounds, `ERROR_FILE_NOT_FOUND` vs corrupt blob, dry-run gates), `display.rs` (`DisplayConfig` retry + dedup) merged on `main`. Currently `in-review` pending one safe real-Windows verification pass (HDR display, Night Light registry toggle, external DDC/CI monitor brightness, Recycle Bin, USB removable disk eject, Explorer `Hidden`/`HideFileExt`, Hide/Quit All Apps), after which tick `one real run on Windows behaves as 'Our spec'` in `SYS-16..22.md` and mark `done`.

- **SNIP-01 (Snippet keyword expansion — system-wide `WH_KEYBOARD_LL` + UIA `IsPassword`)**: Code + 73 `zug-snip` unit tests (`expander`, `hook`, `placeholders`, `store`, `import_export`) + all 7 `zug-oracle` review fixes (`LLKHF_INJECTED` early return, returned TID + `wFlags=0x4` dead-key-safe `ToUnicodeEx`, off-hook STA `ComGuard` UIA check failing closed + handler dispatch thread, `GlobalFree` guard, non-panicking chrono format/calc recursion depth) + scenarios `snip-02..04` (`SNIP-02/03/04` in `in-review` waiting only on `SNIP-01` dependency) merged on `main`. Marked `blocked` pending one safe real-Windows verification pass with **Raycast closed** (verify physical expansion + password-field suppression), after which tick `one real run on Windows works with Raycast closed` in `docs/spec/features/SNIP-01.md` and mark `SNIP-01..04` `done`.

- **WINT-11 (Focus sessions — block apps & sites)**: State machine (`FocusSession`, Pomodoro presets, `BlockPolicy`, dry-run-gated `enforce_block`/`guard_tick`) + `hosts_block.rs` marker generator/parser (`# >>> ZUG-FOCUS-BEGIN` / `# <<< ZUG-FOCUS-END`, `ZUG_FOCUS_HOSTS` staging, explicit refusal to touch live `System32\hosts`) + `lab/scenarios/wint-11.toml` + `browser.rs`/`dictation.rs` `RUN_SWITCH` race fix merged on `main` (`crates/zug-win/src/{focus_session,hosts_block}.rs`, `82` `zug-win` tests). Needs_admin (`hosts` file write): elevated admin execution by user to merge staged hosts entries into `%SystemRoot%\System32\drivers\etc\hosts`. Marked `blocked` pending user admin run.

- **CORE-15 (Game Mode — pause hotkeys while a game is foreground)**: Win32 adapter (`ForegroundGameMonitor` using dedicated Win32 message-pump thread for `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` / `UnhookWinEvent`, `SHQueryUserNotificationState`, foreground rect coverage check, HKCU `GameBar` / `GameConfigStore` probes behind `skip_if_dry_run`) + `247` `zug-app` unit tests + `core-15` scenario merged on `main`. Marked `blocked` pending one real-Windows verification pass with **Raycast closed** (verify hotkeys pause while a game/fullscreen window is foreground and resume afterward, then tick `one real run on Windows works with Raycast closed` in `docs/spec/features/CORE-15.md` and run `cargo xtask spec status CORE-15 done`).

- **SYS-23..28 (Wi-Fi, Bluetooth, Airplane Mode, Notifications/DND, Clipboard/Temp Clean, Task Manager/Restart Explorer)**: Code (`crates/zug-sys/src/{wifi,bluetooth,airplane,notifications,maintenance,sysmgr,com,catalog,exec}.rs`: WLAN/WinRT Radio/`ComGuard`, canonicalized `%TEMP%` hardening skipping reparse points, session+image-verified `explorer.exe` restart recovery, all dry-run gated) + 77 `zug-sys` unit tests + 6 scenarios (`sys-23..28`) merged on `main`. Currently `in-review` pending one safe real-Windows verification pass (WLAN toggle, BT radio toggle, Airplane toggle, DND settings, Empty Clipboard / Clear Temp Files, Open Task Manager / Restart Explorer), after which tick `one real run on Windows behaves as 'Our spec'` in `SYS-23..28.md` and mark `done`.

- **FILE-01 (Instant filename index — NTFS MFT + USN journal, `needs_admin: true`) & FILE-02..10 (`in-review` on `FILE-01`)**: Full `zug-index` engine (USN V2/V3 128-bit parser, `FSCTL_QUERY_USN_JOURNAL`/`FSCTL_ENUM_USN_DATA`/`FSCTL_READ_USN_JOURNAL`, `zug-indexer` SCM + pipe protocol, `IndexStore` SQLite WAL + fixed-point FRN/volume/dir cascade, fallback `notify` walker, metadata/filters/ignore/content full-text index + dry-run Windows Search seam/Quick Look/15 file actions/CF_HDROP drag/scopes — `110` `zug-index` tests + 9 scenarios `file-02..10` + 4 rounds of `zug-oracle` hardening) merged on `main`. `FILE-01` is marked `blocked` pending elevated user run (`sc.exe create zug-indexer`, verify live C: MFT scan < 3 s + USN liveness across reboot, then tick both boxes in `docs/spec/features/FILE-01.md`, run `cargo xtask spec status FILE-01 done`, and mark `FILE-02..10` `done`).




