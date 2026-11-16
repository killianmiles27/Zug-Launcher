---
id: CORE-17
title: "IME & international input"
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-17 — IME & international input

## Raycast behaviour (parity target)
Standard text input.

## Our spec
Full TSF/IME composition in search bar (CJK), dead keys, AltGr. Never treat AltGr (Ctrl+Alt) as our shortcut.

## Windows API / hook
TSF / IMM32 (GPUI handles)

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-17.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented IME & international input as pure, lab-safe policy
(GPUI owns the TSF/IMM32 text sink per "TSF / IMM32 (GPUI handles)"):
- crates/zug-platform/src/ime.rs: mirrored Win32 message constants
  (WM_CHAR 0x0102, WM_DEADCHAR 0x0103, WM_IME_STARTCOMPOSITION 0x010D,
  WM_IME_ENDCOMPOSITION 0x010E, WM_IME_COMPOSITION 0x010F) + GCS_*
  indices from imm.h; classify_message / CompositionUpdate (flags
  tested independently with &, lParam==0 is cancellation);
  AltGr guard alt_gr_active / is_altgr_chord / suppress_shortcut_for_altgr
  (extended VK_RMENU + any Ctrl, reusing hotkey::ModifierState so
  Euro-layout @ \ { [ € never dispatch as Ctrl+Alt shortcuts;
  ALT_GR_OUTPUT_CHARS for diagnostics); UTF-16 surrogate decoding
  (combine_surrogates, WCharDecoder buffering a high surrogate across
  two WM_CHAR messages, decode_utf16, clamp_cursor_utf16).
  Tests: constants_match_win32, classify_maps_every_ime_message,
  classify_ignores_non_ime_messages,
  composition_update_tests_each_flag_independently,
  altgr_needs_extended_rmenu_with_ctrl, left_alt_with_ctrl_is_not_altgr,
  suppress_shortcut_only_for_character_chords,
  altgr_output_characters_match_euro_layouts,
  synthetic_altgr_sequence_suppresses_through_state_machine,
  surrogates_classify_and_combine,
  wchar_decoder_buffers_high_across_two_messages,
  utf16_helpers_count_and_snap.
- crates/zug-app/src/ime.rs: ImeInputState (composition_text,
  cursor_utf16, CompositionSelection anchor/cursor, pending_dead_char,
  composing flag), start/update/commit/cancel, apply_composition_update
  (COMPSTR/RESULTSTR/cancellation), gate_key/handle_key (Escape cancels
  the composition first instead of hiding the launcher, Enter commits
  instead of launching, Down/Up/Tab navigate candidates), dead-key
  compose_dead_key (~80 accents, case-preserving, non-combinable emits
  dead char + char), should_suppress_shortcut / _for_modifiers.
  Tests: new_state_is_idle, composition_update_clamps_cursor_and_selection,
  commit_returns_preedit_and_ends_composition,
  cancel_discards_preedit_and_keeps_launcher_open,
  escape_inside_composition_cancels_instead_of_hiding,
  enter_inside_composition_commits_instead_of_launching,
  arrows_navigate_candidates_not_launcher_selection,
  backspace_edits_preedit_only_while_composing, dead_keys_compose_accents,
  altgr_never_dispatches_a_shortcut,
  composition_updates_with_result_and_cancellation,
  cjk_composition_with_cursor_and_emoji_round_trip,
  platform_event_alias_and_key_aliases.
- lab/scenarios/core-17.toml proves the shell side on a live lab
  instance (the pipe has no composition RPC and lab windows are
  WS_EX_NOACTIVATE, so WM_IME_* never fires in lab — AGENTS.md §2.2):
  CJK type "你好" renders, backspace deletes one CJK character,
  search recovers to hdr / Toggle HDR. Result: cargo xtask lab
  --filter core-17 passes (run-13796: top Toggle HDR, row_count 1,
  query hdr, visible true, lint clean 9 rules/15 nodes,
  keystroke_to_results 0.028 ms vs 8 ms budget); contact sheet
  target/lab/run-13796/contact-sheet.png reviewed in-session:
  CJK in the search bar, correct footer/Quick-AI rhythm, no overlap
  or cramping, matches design-tokens geometry. cargo xtask check green
  (fmt, clippy -D warnings, test, spec ok, perf smoke, lab selftest,
  ui-lint clean 40 nodes). No new dependencies.
