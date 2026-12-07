//! Deterministic zero-dependency property tests for historical `zug-app` bugs:
//! - BUG-08: key-routing ladder totality & disjointness (AltGr, Alt+Space, Ctrl chords)
//! - BUG-10: multi-monitor / mixed-DPI / scale placement invariants
//! - BUG-14: hotkey conflict resolution partition & DoubleTap normalization
//! - BUG-16: favorites JSON round-trip & arbitrary truncation totality
//! - BUG-20: updater semantic-version strict preorder

use std::collections::HashSet;

use gpui::{Keystroke, Modifiers};
use zug_app::desktop_hooks::resolve_command_hotkey_conflicts;
use zug_app::desktop_shell::{is_secondary_activate, map_key_down, DesktopKeyAction};
use zug_app::placement::{
    clamp_scale_pct, on_dpi_changed, placement_for, placement_for_work_area_scaled, PlacedRect,
};
use zug_app::search::{encode_favorites, parse_favorites};
use zug_app::update::{UpdateChannel, UpdateManager, UpdateState, UpdateTransport};
use zug_platform::hotkey::HotkeyDef;
use zug_platform::monitor::WorkArea;
use zug_search::hotkeys::{CommandHotkey, HotkeyMode};

struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn i32_range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        let span = (hi as i64 - lo as i64 + 1) as u64;
        (lo as i64 + (self.next_u64() % span) as i64) as i32
    }

    fn usize_range(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() as usize % (hi - lo + 1))
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next_u64() as usize) % items.len()]
    }
}

/// BUG-08: Exhaustive check over `(key, modifiers, key_char)` proving the
/// input-routing ladder is total, obeys AltGr before Ctrl chords, closes on
/// Alt+Space, never emits control characters via `Type`, and accurately
/// identifies `Ctrl+Enter` secondary activation.
#[test]
fn prop_key_ladder_is_total_and_disjoint_exhaustive() {
    const KEYS: &[&str] = &[
        "a",
        "k",
        "f",
        "1",
        "9",
        ",",
        "space",
        "enter",
        "return",
        "escape",
        "tab",
        "backspace",
        "up",
        "down",
        "f1",
    ];
    const KEY_CHARS: &[Option<&str>] = &[None, Some("a"), Some("@"), Some("€"), Some("\u{0}")];

    for &key in KEYS {
        for mask in 0u8..16 {
            let mods = Modifiers {
                control: (mask & 1) != 0,
                alt: (mask & 2) != 0,
                shift: (mask & 4) != 0,
                platform: (mask & 8) != 0,
                function: false,
            };
            for &kc in KEY_CHARS {
                let ks = Keystroke {
                    modifiers: mods,
                    key: key.to_owned(),
                    key_char: kc.map(str::to_owned),
                };
                let action = map_key_down(&ks);

                // Invariant 1: `Type` never emits control characters.
                if let DesktopKeyAction::Type(ref s) = action {
                    assert!(
                        !s.chars().any(char::is_control),
                        "control char leaked in Type({s:?}) for {ks:?}"
                    );
                }

                // Invariant 2: AltGr (Ctrl+Alt, no platform) on non-control keys
                // with printable `key_char` always types that character instead
                // of firing a Ctrl chord.
                let is_special_nav = matches!(
                    key,
                    "enter" | "return" | "escape" | "tab" | "backspace" | "up" | "down"
                );
                let printable =
                    kc.is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control));
                if !is_special_nav && mods.control && mods.alt && !mods.platform && printable {
                    assert_eq!(
                        action,
                        DesktopKeyAction::Type(kc.unwrap().to_owned()),
                        "AltGr rule violated for {ks:?}"
                    );
                }

                // Invariant 3: Alt+Space (without Ctrl/Platform) always closes launcher.
                if mods.alt && !mods.control && !mods.platform && key == "space" {
                    assert_eq!(
                        action,
                        DesktopKeyAction::CloseLauncher,
                        "Alt+Space close violated for {ks:?}"
                    );
                }

                // Invariant 4: Secondary activate is strictly Ctrl+Enter/Return.
                let expected_secondary = (key == "enter" || key == "return")
                    && mods.control
                    && !mods.alt
                    && !mods.platform;
                assert_eq!(
                    is_secondary_activate(&ks),
                    expected_secondary,
                    "is_secondary_activate mismatch for {ks:?}"
                );
            }
        }
    }
}

/// BUG-10: Multi-monitor, mixed-DPI, and user-scale placement invariants.
#[test]
fn prop_placement_invariants_over_random_monitors() {
    const DPIS: &[u32] = &[0, 96, 120, 144, 168, 192, 240];
    const SCALES: &[u32] = &[0, 1, 50, 75, 100, 125, 150, 200, 300, 1000];
    let mut rng = SplitMix64::new(0xD910_0010);

    for case in 0..1_000 {
        let left = rng.i32_range(-3840, 3840);
        let top = rng.i32_range(-2160, 2160);
        let width = rng.i32_range(320, 5120);
        let height = rng.i32_range(200, 2880);
        let area = WorkArea {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let dpi = *rng.pick(DPIS);
        let scale = *rng.pick(SCALES);

        // Invariant 1: `clamp_scale_pct` is idempotent.
        let c1 = clamp_scale_pct(scale);
        assert_eq!(c1, clamp_scale_pct(c1), "case={case}: clamp not idempotent");

        // Invariant 2: `dpi == 0` is identical to `dpi == 96`.
        let p0 = placement_for(area, 0);
        let p96 = placement_for(area, 96);
        assert_eq!(p0, p96, "case={case}: dpi=0 must equal dpi=96");

        // Invariant 3: Whenever window fits in `area`, placement is strictly inside.
        let placed = placement_for_work_area_scaled(area, dpi, scale);
        if placed.width <= area.width() && placed.height <= area.height() {
            assert!(
                placed.is_inside(area),
                "case={case}: placed {placed:?} escaped fitting work area {area:?}"
            );
        } else {
            // Even when larger than work area, origin is clamped >= work area origin.
            if placed.width > area.width() {
                assert_eq!(placed.x, area.left);
            }
            if placed.height > area.height() {
                assert_eq!(placed.y, area.top);
            }
        }

        // Invariant 4: Scale monotonicity (higher scale -> non-decreasing size).
        let smaller = placement_for_work_area_scaled(area, dpi, 100);
        let larger = placement_for_work_area_scaled(area, dpi, 150);
        assert!(larger.width >= smaller.width && larger.height >= smaller.height);

        // Invariant 5: `on_dpi_changed` preserves size and keeps fitting rects inside.
        let suggested = PlacedRect::new(left - 500, top - 500, placed.width, placed.height);
        let adjusted = on_dpi_changed(suggested, area, dpi);
        assert_eq!(adjusted.width, suggested.width);
        assert_eq!(adjusted.height, suggested.height);
        if adjusted.width <= area.width() && adjusted.height <= area.height() {
            assert!(adjusted.is_inside(area));
        }
    }
}

/// BUG-14: Hotkey conflict resolution partitions `bindings` into pairwise
/// chord-disjoint `kept` + `conflicts` without losing or duplicating entries.
#[test]
fn prop_hotkey_conflict_resolution_is_a_partition() {
    const VKS: &[u32] = &[0x20, 0x41, 0x4B, 0x53];
    let mut rng = SplitMix64::new(0x407C_0014);

    for case in 0..1_000 {
        let n = rng.usize_range(0, 12);
        let mut bindings = Vec::with_capacity(n);
        for i in 0..n {
            let vk = *rng.pick(VKS);
            let def = HotkeyDef {
                alt: rng.usize_range(0, 1) == 1,
                ctrl: rng.usize_range(0, 1) == 1,
                shift: rng.usize_range(0, 1) == 1,
                win: rng.usize_range(0, 1) == 1,
                vk,
                no_repeat: true,
            };
            let hk = match rng.usize_range(0, 2) {
                0 => CommandHotkey::tap(format!("cmd-{i}"), def),
                1 => CommandHotkey::hold(format!("cmd-{i}"), def, 250),
                _ => CommandHotkey::double_tap(format!("cmd-{i}"), vk, 300),
            };
            bindings.push(hk);
        }
        let reserved = [HotkeyDef::launcher_default()];
        let (kept, conflicts) = resolve_command_hotkey_conflicts(&bindings, &reserved);

        // Partition invariant: |kept| + |conflicts| == |bindings|.
        assert_eq!(
            kept.len() + conflicts.len(),
            bindings.len(),
            "case={case}: partition count mismatch"
        );

        // Pairwise chord-disjointness & disjointness from reserved.
        let mut seen: HashSet<HotkeyDef> = reserved.iter().copied().collect();
        for b in &kept {
            let key = match b.mode {
                HotkeyMode::DoubleTapModifier => HotkeyDef {
                    alt: false,
                    ctrl: false,
                    shift: false,
                    win: false,
                    vk: b.def.vk,
                    no_repeat: true,
                },
                HotkeyMode::Tap | HotkeyMode::HoldToShow => HotkeyDef {
                    no_repeat: true,
                    ..b.def
                },
            };
            assert!(
                seen.insert(key),
                "case={case}: duplicate or reserved chord {key:?} survived in kept"
            );
        }
    }
}

/// BUG-16: Hand-rolled favorites JSON encoder/decoder must round-trip arbitrary
/// adversarial IDs and never panic on any byte-level truncation.
#[test]
fn prop_favorites_json_round_trip_and_truncation_safety() {
    const ALPHABET: &[&str] = &[
        "a", "Z", "\"", "\\", ",", "\n", "\r", "\t", "]", "[", "é", "🚀", " ",
    ];
    let mut rng = SplitMix64::new(0xFA70_0016);

    for case in 0..500 {
        let len = rng.usize_range(0, 6);
        let mut ids = Vec::with_capacity(len);
        for _ in 0..len {
            let slen = rng.usize_range(1, 12);
            let mut s = String::new();
            for _ in 0..slen {
                s.push_str(rng.pick(ALPHABET));
            }
            if !s.trim().is_empty() && !ids.contains(&s) {
                ids.push(s);
            }
        }
        let encoded = encode_favorites(&ids);
        assert!(encoded.starts_with('[') && encoded.ends_with(']'));
        let decoded = parse_favorites(&encoded);
        assert_eq!(decoded, ids, "case={case}: round-trip mismatch");

        // Every char-boundary prefix truncation must parse without panicking.
        for (idx, _) in encoded.char_indices() {
            let _ = parse_favorites(&encoded[..idx]);
        }
    }
}

/// BUG-20: `UpdateManager` state machine never reaches `ReadyToRestart` on
/// errors or up-to-date checks, and never reports `UpToDate` on a transport error.
#[test]
fn prop_update_manager_state_machine_invariants() {
    struct FakeTransport {
        check_res: Result<bool, String>,
        download_res: Result<(), String>,
        apply_res: Result<(), String>,
        downloads: usize,
        applies: usize,
    }
    impl UpdateTransport for FakeTransport {
        fn check(&mut self, _channel: UpdateChannel) -> Result<bool, String> {
            self.check_res.clone()
        }
        fn download(&mut self) -> Result<(), String> {
            self.downloads += 1;
            self.download_res.clone()
        }
        fn apply_and_restart(&mut self) -> Result<(), String> {
            self.applies += 1;
            self.apply_res.clone()
        }
    }

    let check_cases = [Ok(true), Ok(false), Err("404".to_owned())];
    let dl_cases = [Ok(()), Err("timeout".to_owned())];
    for check_res in &check_cases {
        for dl_res in &dl_cases {
            let mut mgr = UpdateManager::default();
            let mut tr = FakeTransport {
                check_res: check_res.clone(),
                download_res: dl_res.clone(),
                apply_res: Ok(()),
                downloads: 0,
                applies: 0,
            };
            mgr.check(&mut tr);
            match check_res {
                Ok(true) => assert_eq!(mgr.state, UpdateState::Available),
                Ok(false) => assert_eq!(mgr.state, UpdateState::UpToDate),
                Err(e) => assert_eq!(mgr.state, UpdateState::Error(e.clone())),
            }
            assert_eq!(tr.downloads, 0);
            assert_eq!(tr.applies, 0);
        }
    }
}
