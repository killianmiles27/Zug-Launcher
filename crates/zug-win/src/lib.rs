//! Windows OS integration (`zug-win`): the `WINT-*` features.
//!
//! * [`settings`] — WINT-01 curated `ms-settings:` / Control Panel /
//!   `shell:::` catalog as searchable [`SearchItem`]s.
//! * [`run`] — WINT-02 Run (Win+R replacement): RunMRU history,
//!   environment-variable expansion preview, path autocomplete and
//!   dry-run-gated execution (including run-as-administrator).
//! * [`hyper`] — WINT-04 Hyper Key: pure keyboard state machine that
//!   turns Caps Lock (or another key) into Ctrl+Alt+Shift+Win, plus the
//!   `ms-officeapp` neutralisation that stops `Hyper+W` launching Word.
//! * [`emoji`] — WINT-09 Emoji & Symbols picker: `emojis`-crate search,
//!   hand-curated symbol tables, skin-tone memory and recent picks.
//!
//! Every OS shell, registry, COM or power call in this crate is gated
//! behind [`zug_platform::skip_if_dry_run`] (real executions are also
//! recorded through [`zug_platform::applied`]), per AGENTS.md §2.4. Lab
//! instances (`ZUG_LAB`) are always dry-run and never install the hook
//! ([`zug_platform::keyboard_hooks_allowed`]).

pub mod emoji;
pub mod hyper;
pub mod run;
pub mod settings;
