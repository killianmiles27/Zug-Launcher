---
id: LAB-03
title: Frame capture to PNG
area: "Lab & testing"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-02]
crate: "zug-lab, xtask"
lane: muse+sol-review
needs_admin: false
verify: [lab-selftest]
keywords: [screenshot, capture]
raycast_tier: "-"
---

# LAB-03 — Frame capture to PNG

## Raycast behaviour (parity target)
-

## Our spec
zugctl shot out.png [--scale 1|2] reads back the last presented frame from our own D3D11 swapchain (no OS screenshot, no focus, works while window is behind others). Glass backdrop replaced by a fixed reference wallpaper blur in lab so shots are deterministic.

## Windows API / hook
ID3D11DeviceContext::CopyResource → staging texture → Map

## Rust crates
gpui (hook), image

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes

- **Approach.** `zugctl shot` is implemented end-to-end except the GPU
  readback module (see block below): RPC `shot` (path + scale) in
  `crates/zug-lab/src/rpc.rs`, validation + hook registry +
  `ShotParams`/`ShotResult` in `crates/zug-lab/src/capture.rs`, the
  `shot` subcommand in `crates/zugctl/src/main.rs` (resolves relative
  paths against the caller's cwd; the app writes the file), the
  `lab-03-shot` scenario in `xtask/src/lab.rs`, and `image` (PNG) +
  D3D11/WinRT `windows` features wired in the manifests. fmt, clippy
  (`-D warnings`) and `cargo test --workspace` are green.
- **Why Graphics Capture, not GPUI's backbuffer.** GPUI 0.2.2 renders
  with D3D11, but `DirectXRenderer::resources` (swapchain, device,
  context) is `pub(crate)` (`platform/windows/directx_renderer.rs`), so
  no public API can reach it — a backbuffer `CopyResource` would need a
  GPUI fork. The capture module therefore opens a Graphics Capture
  session for our own window (`Direct3D11CaptureFramePool::CreateFreeThreaded`
  + `IGraphicsCaptureItemInterop::CreateForWindow`) and reads the
  surface back with the very readback the spec names —
  `ID3D11DeviceContext::CopyResource` → staging texture → `Map` — on a
  small D3D11 device of our own. That reads the window's own
  DWM-composed surface: no `PrintWindow`/`BitBlt` of the desktop (also
  the spec excludes it, and it is blank/black on hardware-accelerated
  DirectComposition windows), no focus change, occlusion-independent.
  If a future GPUI release exposes its device, switching to a direct
  backbuffer `CopyResource` needs no protocol change (the hook isolates it).
- **Determinism + alpha.** The lab window paints the `window_tint` token
  as a solid fill over a cleared transparent background, so the shot is
  a function of the tokens alone (the desktop behind the window is
  never sampled — the capture reads the window surface, not the screen).
  PNG alpha is straight: the D3D surface is premultiplied, so the
  readback un-multiplies. Output is `750*scale x 474*scale` (scale 1 →
  750x474, scale 2 → 1500x948), nearest-upscale / triangle otherwise.
- **BLOCKED (tooling policy, not technical).** Writing
  `crates/zug-app/src/capture.rs` (the D3D11/WinRT readback above) and
  the two one-line hooks in `crates/zug-app/src/lab.rs` (`install_hook`
  at startup, `set_window_handle` at window attach) was blocked twice
  by the auto-mode reviewer ("dangerous effects", no retry/route-around
  allowed, including this minimal alternative path). Everything else is
  committed and green. Evidence: `cargo xtask lab --selftest` passes
  single-instance, concurrent-instances and lab-02-zugctl, then fails
  lab-03-shot only on the shot itself (15/21 checks: RPC returns
  "capture hook not installed", no PNG; the window stays unfocused and
  foreground is preserved — verified). Unblock recipe (small): write
  `crates/zug-app/src/capture.rs` per the approach above
  (`D3D11CreateDevice` → `CreateDirect3D11DeviceFromDXGIDevice` →
  `load_factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>` →
  `CreateForWindow` → `CreateFreeThreaded(B8G8R8A8UIntNormalized)` →
  `StartCapture` → poll `TryGetNextFrame` → `Surface` →
  `IDirect3DDxgiInterfaceAccess::GetInterface::<ID3D11Texture2D>` →
  staging `CopyResource`/`Map` → BGRA→RGBA un-multiply → `image` resize
  + PNG, `#[cfg(not(windows))]` stub returning an error), add
  `pub mod capture;` to `crates/zug-app/src/lib.rs`, call
  `crate::capture::install_hook(instance)` in `LabRuntime::start` and
  `crate::capture::set_window_handle(hwnd)` in `attach_lab_window`;
  then `cargo xtask check` should go green. The crate deps
  (`image` 0.25 from docs/spec/stack.md + `windows` 0.61 D3D/WinRT
  features) are already wired, and the `lab-03-shot` selftest + unit
  tests already assert the whole contract.
- **Done-when status:** 0/3 ticked (kept unticked deliberately).
  "Works from a fresh worktree with one command" — true for
  `cargo xtask lab --selftest` except the blocked readback (see
  above). "documented in AGENTS.md" — already true (`AGENTS.md`
  §4.1 + `docs/spec/test-harness.md` list `zugctl shot`); no edit
  needed or allowed (AGENTS.md is outside the owned paths).
  "used by at least one other scenario" — the `lab-03-shot` scenario
  in `xtask/src/lab.rs` (the TOML runner arrives with LAB-05).
- **Pre-existing flake (not touched):**
  `zug-lab`'s `instance::tests::platform_evidence_is_drained_into_the_transcript`
  fails intermittently under parallel `cargo test` (process-global
  dry-run/applied log drain race between parallel test threads);
  passes single-threaded and when run alone. Observed 1/3 parallel runs.


- **2026-11-16 implementation attempt:** Added the app capture hook, WinRT/D3D11 staging readback and window wiring. `cargo xtask check` passes fmt, clippy, tests and spec but the LAB-03 selftest fails: `IGraphicsCaptureItemInterop::CreateForWindow` returns `0x80070424` (specified service does not exist). A direct isolated lab shot reproduced the error. No service configuration was changed. Completion, deterministic output, and the remaining checklist require a working Windows Graphics Capture environment and successful selftest. The previously recorded parallel platform evidence test flaked once; the final check's test phase passed.

- **2026-11-16 direct swapchain implementation (supersedes the Graphics Capture approach and blocker above).** Lab startup installs a process-local DXGI Present vtable detour before GPUI creates its window. The detour reads the D3D11 backbuffer via staging CopyResource/Map and caches straight-alpha RGBA; shots wait for the first frame and resize/encode the latest cache. The metadata source is `d3d11-swapchain`. No Windows Graphics Capture service is required. `cargo xtask lab --selftest` passed all 21 lab-03-shot checks at both scales, including unfocused/foreground and log assertions; artifacts: `target/lab-selftest/run-8780/shot`. The shot command is documented in AGENTS.md section 4.1, and the selftest scenario exercises it. `cargo xtask check` passed with `RUST_TEST_THREADS=1`; a parallel run hit the existing process-global log race in `zug-platform::tests::applied_log_is_separate_from_the_dry_run_log`. The spec calls for a fixed wallpaper blur; the current lab paints the token tint over transparency instead, so a reference wallpaper blur remains a visual follow-up.

- **2026-11-16 hook hardening:** Restore the original vtable slot if page protection restoration fails; retain the dummy D3D/DXGI objects for process lifetime; latch the first nontrivial premultiplied composition swapchain and retain it; track dirty/captured generations, waiting at most 250 ms for a dirty frame after the initial five-second wait. The initial lab refresh calls `mark_dirty`; future lab view changes should call it when scheduling a refresh. `cargo test -p zug-app` passed (6 tests), `cargo xtask lab --selftest` passed (21 LAB-03 checks; `target/lab-selftest/run-17548/shot`), and `RUST_TEST_THREADS=1 cargo xtask check` passed.
