//! Snippets crate (`zug-snip`, SNIP-01..04).
//!
//! Four features, same pure-core + dry-run hook split as
//! `zug-clip/src/winv.rs`:
//!
//! * **SNIP-01** [`expander`]: deterministic keyword-expansion
//!   state machine (Immediate / AfterDelimiter, within-words,
//!   disabled apps, modifier/AltGr reset, repeats, `LLKHF_INJECTED`
//!   ignore, password-field guard, ring buffer + Aho-Corasick,
//!   replacement planning). [`hook`] is the dry-run-gated
//!   `WH_KEYBOARD_LL` wrapper + `ToUnicodeEx` translation + UIA
//!   `IsPassword` check + Backspace×n/`KEYEVENTF_UNICODE`/paste
//!   replacement. It never installs in lab or `ZUG_DRY_RUN=1`.
//! * **SNIP-02** [`placeholders`]: dynamic placeholder engine
//!   (`{clipboard}`, `{snippet}` with a cycle guard, `{cursor}`,
//!   `{date}`/`{time}`/`{datetime}`/`{day}` with chrono
//!   offset/format/locale, `{uuid}`, `{selection}`, `{argument}`,
//!   `{calculator}`, `{browser-tab}`, `{env}`, `{random}`,
//!   `{counter}`, `{window-title}`, `{app-name}`, `{file-selection}`)
//!   plus modifiers (`uppercase` … `sha256`). Purely testable with
//!   a fixed context + seeded RNG.
//! * **SNIP-03** [`store`]: SQLite (WAL) CRUD + folders, tags, pin,
//!   duplicate, 65K char cap, HTML/RTF rich text, and fuzzy search
//!   over name/keyword/content via `zug-search`.
//! * **SNIP-04** [`import_export`]: JSON import/export plus
//!   importers for Raycast JSON, TextExpander, aText, Espanso YAML
//!   and PhraseExpress XML.

pub mod expander;
pub mod hook;
pub mod import_export;
pub mod model;
pub mod placeholders;
pub mod store;
pub mod util;

/// Crate name (kept from the scaffold; also used by tests).
pub fn crate_name() -> &'static str {
    "zug-snip"
}

pub use expander::{
    plan_replacement, ExpandOutcome, Expander, ExpanderConfig, Expansion, KeywordEntry, Mode,
    ReplacementMode, ReplacementPlan,
};
pub use hook::{
    install_snippet_hook, perform_replacement, uninstall_snippet_hook, HookError, SnippetHookHandle,
};
pub use import_export::{detect_format, export_json, parse_import, ImportError, ImportFormat};
pub use model::{NewSnippet, Snippet, SnippetKind, MAX_SNIPPET_CHARS};
pub use placeholders::{expand, expand_text, ExpandedTemplate, PlaceError, PlaceholderContext};
pub use store::{search_snippets, ImportReport, SnippetHit, SnippetStore, StoreError};
