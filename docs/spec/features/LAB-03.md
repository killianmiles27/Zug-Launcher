---
id: LAB-03
title: Frame capture to PNG
area: "Lab & testing"
priority: P0
phase: 1
status: not-started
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
- [ ] Works from a fresh worktree with one command
- [ ] documented in AGENTS.md
- [ ] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
