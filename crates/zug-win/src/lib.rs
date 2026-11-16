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
//! * [`games`] — WINT-03 Games launcher: Steam VDF/ACF, Epic .item,
//!   GOG registry and Xbox MSIX parsers into [`SearchItem`]s.
//! * [`selection`] — WINT-05 Explorer selection & selected text
//!   (UIA `GetSelection` + Ctrl+C clipboard fallback, Explorer
//!   `IShellWindows` walk), every COM block dry-run gated.
//! * [`auto_quit`] — WINT-07 Auto Quit idle apps: deterministic
//!   foreground-inactivity tracker + dry-run-gated graceful/hard quit.
//! * [`focus_session`] — WINT-11 Focus sessions: pure Pomodoro state
//!   machine + block/allow list with dry-run-gated minimise, focus
//!   redirect and `TerminateProcess`.
//! * [`screenshots`] — WINT-08 Screenshots search: folder index
//!   plus injectable `Windows.Media.Ocr` OCR trait.
//! * [`translator`] — WINT-10 Translator: `whatlang` detection,
//!   pinned pairs, DeepL request builder + `zug-ai` port.
//! * [`calendar`] — WINT-12 Calendar: Graph/Google JSON parsers,
//!   PKCE challenge builder, Teams/Zoom/Meet link extractor.
//! * [`notes`] — WINT-13 Notes: markdown outline/todo parsing,
//!   in-memory note store, floating-window + send-to-AI payloads.
//! * [`scripts`] — WINT-14 Script Commands: `@raycast` / `@zug`
//!   header parser, modes, ANSI stripping and dry-run run plans.
//!
//! Every OS shell, registry, COM or power call in this crate is gated
//! behind [`zug_platform::skip_if_dry_run`] (real executions are also
//! recorded through [`zug_platform::applied`]), per AGENTS.md §2.4. Lab
//! instances (`ZUG_LAB`) are always dry-run and never install the hook
//! ([`zug_platform::keyboard_hooks_allowed`]).

pub mod auto_quit;
pub mod calendar;
pub mod emoji;
pub mod focus_session;
pub mod games;
pub mod hosts_block;
pub mod hyper;
pub mod notes;
pub mod run;
pub mod screenshots;
pub mod scripts;
pub mod selection;
pub mod settings;
pub mod translator;

pub mod browser;
pub mod catalog;
pub mod dictation;
