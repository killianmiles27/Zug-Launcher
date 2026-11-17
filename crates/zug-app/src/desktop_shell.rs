//! Interactive desktop shell for non-lab standalone mode (DESK-02).
//!
//! [`DesktopShell`] is the GPUI-side state the real window owns: the
//! shared [`LabAppState`] (backed by [`crate::desktop_catalog::DesktopCatalog`]'s
//! evaluator), the [`crate::desktop_exec::DesktopExecContext`] dispatcher,
//! the two cross-thread flags the `main.rs` poll loop consumes
//! (`hide_requested`, `quit_requested`), and the [`gpui::FocusHandle`] the
//! root element tracks so the window receives keystrokes. It exists
//! separately from [`crate::LauncherView`] so the keyboard mapping
//! ([`map_key_down`]) stays a pure, unit-testable function and the view
//! wiring in `lib.rs` stays a thin `track_focus` + `on_key_down` attach
//! that only exists when `LauncherView::desktop(...)` was used.
//!
//! Lab mode never constructs this: [`crate::LauncherView::new`] and
//! [`crate::LauncherView::with_app_state`] keep `desktop: None`, so lab
//! layout dumps and ui-lint nodes are bit-identical to pre-DESK-02.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui::FocusHandle;
use zug_ai::{ChatRequest, Message, ModelRef, QuickAiSession};
use zug_lab::LabAppState;

use crate::desktop_exec::DesktopExecContext;

/// Inline Quick AI mode (DESK-03): Tab from root search toggles it, pre-filling prompt from the typed query. Enter dispatches on a background thread; Esc/Tab returns to root.
#[derive(Clone, Debug)]
pub struct QuickAiState {
    pub active: bool,
    pub prompt: String,
    pub session: QuickAiSession,
    pub status: String,
    pub pending: bool,
}

fn quick_ai_default_model() -> ModelRef {
    ModelRef::new("openai", "gpt-4o-mini")
}

fn quick_ai_initial_status(session: &QuickAiSession) -> String {
    if let Some(answer) = session.last_answer() {
        answer.to_owned()
    } else {
        "Add your AI key in Settings, then press Enter to ask.".to_owned()
    }
}

impl QuickAiState {
    pub fn new() -> Self {
        let session = QuickAiSession::new(quick_ai_default_model());
        let status = quick_ai_initial_status(&session);
        Self {
            active: false,
            prompt: String::new(),
            session,
            status,
            pending: false,
        }
    }
    pub fn enter(&mut self, prefill: &str) {
        self.active = true;
        self.prompt = prefill.to_owned();
        self.status = quick_ai_initial_status(&self.session);
        self.session.touch();
    }
    pub fn exit(&mut self) {
        self.active = false;
        self.session.touch();
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn push_text(&mut self, text: &str) {
        self.prompt.push_str(text);
        self.session.touch();
    }
    pub fn pop_char(&mut self) -> bool {
        let deleted = self.prompt.pop().is_some();
        if deleted {
            self.session.touch();
        }
        deleted
    }
    pub fn model_label(&self) -> String {
        let model = self.session.model();
        if model.is_set() {
            format!("{} / {}", model.provider, model.model)
        } else {
            "No model configured".to_owned()
        }
    }
}

impl Default for QuickAiState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_quick_ai(prompt: &str, session: &QuickAiSession) -> Result<String, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("Type a question first, then press Enter.".to_owned());
    }
    let dir = zug_config::ConfigPaths::from_env().dir;
    let registry =
        zug_ai::load_registry(&dir).unwrap_or_else(|_| zug_ai::ProviderRegistry::empty());
    let model = session.model().clone();
    let (provider_id, model_id) = if model.is_set() {
        (model.provider.clone(), model.model.clone())
    } else {
        match registry.all_models().first() {
            Some((provider, model)) => (provider.clone(), model.clone()),
            None => ("openai".to_owned(), "gpt-4o-mini".to_owned()),
        }
    };
    let (kind, auth, base_url) = match registry.find_provider(&provider_id) {
        Some(entry) => (
            Some(entry.adapter_kind()),
            Some(entry.auth_style()),
            entry.effective_base_url(),
        ),
        None => (None, None, String::new()),
    };
    let store = zug_ai::CredentialManagerStore::new();
    let api_key = zug_ai::SecretStore::get(&store, &provider_id).map_err(|err| err.to_string())?;
    let needs_key = auth.is_some_and(|style| style != zug_ai::AuthStyle::None);
    if api_key.is_none() && (needs_key || registry.find_provider(&provider_id).is_none()) {
        return Err(format!(
            "No API key for {provider_id} - add one in Settings, AI (BYOK)."
        ));
    }
    let adapter = zug_ai::adapter_for(&provider_id, kind, auth);
    let mut messages = session.messages();
    messages.push(Message::user(prompt.to_owned()));
    let request = ChatRequest {
        model: model_id,
        messages,
        temperature: None,
        reasoning_effort: None,
        stream: false,
        system: None,
        conversation_id: None,
    };
    let transport = zug_ai::transport::ReqwestTransport::new();
    let response = zug_ai::transport::send_chat(
        adapter.as_ref(),
        &transport,
        &base_url,
        &request,
        api_key.as_ref(),
    )
    .map_err(|err| err.to_string())?;
    Ok(response.text)
}

pub fn submit_quick_ai(shared: Arc<Mutex<QuickAiState>>) {
    let (prompt, session) = {
        let mut guard = shared.lock().expect("quick ai lock poisoned");
        if guard.pending {
            return;
        }
        let prompt = guard.prompt.clone();
        let session = guard.session.clone();
        if prompt.trim().is_empty() {
            guard.status = "Type a question first, then press Enter.".to_owned();
            return;
        }
        guard.pending = true;
        guard.status = "Thinking...".to_owned();
        guard.session.touch();
        (prompt, session)
    };
    std::thread::spawn(move || {
        let outcome = run_quick_ai(&prompt, &session);
        let mut guard = shared.lock().expect("quick ai lock poisoned");
        guard.pending = false;
        match outcome {
            Ok(answer) => {
                guard.session.append_exchange(prompt, answer.clone());
                guard.status = answer;
            }
            Err(message) => {
                guard.status = message;
            }
        }
    });
}

/// GPUI-side desktop state owned by [`crate::LauncherView`].
///
/// `state` is the `LabAppState` the view snapshots for rendering and
/// mutates for keys; `exec` is the side-effect dispatcher `Enter`
/// runs. `hide_requested` / `quit_requested` are the polled flags the
/// `main.rs` 5 ms loop turns into window hide / process quit.
pub struct DesktopShell {
    /// Shared launcher state (desktop catalog evaluator installed).
    pub state: Arc<LabAppState>,
    /// Side-effect dispatcher for `Enter`.
    pub exec: Arc<Mutex<DesktopExecContext>>,
    /// Set when Esc / Enter wants the window hidden.
    pub hide_requested: Arc<AtomicBool>,
    /// Set when `quit-zug` wants the process to exit.
    pub quit_requested: Arc<AtomicBool>,
    /// Root focus handle tracked by the rendered element.
    pub focus: FocusHandle,
    /// Inline Quick AI mode (Tab toggles it).
    pub quick_ai: Arc<Mutex<QuickAiState>>,
}

impl std::fmt::Debug for DesktopShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopShell")
            .field("state", &self.state)
            .field("has_exec", &true)
            .field(
                "hide_requested",
                &self.hide_requested.load(Ordering::Relaxed),
            )
            .field(
                "quit_requested",
                &self.quit_requested.load(Ordering::Relaxed),
            )
            .field("focus", &self.focus)
            .finish()
    }
}

/// What a desktopshell keystroke means for [`crate::LauncherView`].
///
/// Pure mapping output: [`map_key_down`] never touches view state, so
/// every variant is unit-testable headlessly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopKeyAction {
    /// Escape: close actions, close Settings, or hide the launcher.
    Escape,
    /// Enter / Return: dispatch the selected row.
    Activate,
    /// Backspace: delete the query's last character.
    Backspace,
    /// Up: move the selection up (or to the previous Settings page).
    Up,
    /// Down: move the selection down (or to the next Settings page).
    Down,
    /// Tab: toggle inline Quick AI mode (DESK-03).
    QuickAi,
    /// Shift+Tab: move the selection up (or to the previous Settings page).
    ShiftTab,
    /// Ctrl+K: toggle the actions overlay.
    ToggleActions,
    /// Ctrl+,: open Settings.
    OpenSettings,
    /// Ctrl+F: toggle the selected row as a favorite.
    ToggleFavorite,
    /// Ctrl+1..Ctrl+9: jump the selection to that favorite slot.
    JumpTo(u8),
    /// Printable character to append to the query.
    Type(String),
    /// No shell action (modifiers alone, unknown chords).
    Ignore,
}

/// Maps a GPUI keystroke to a [`DesktopKeyAction`].
///
/// The mapping mirrors the task table: `escape`, `enter`/`return`,
/// `backspace`, `up`/`down`/`tab`/`shift+tab`, `ctrl+k`, `ctrl+,`,
/// `ctrl+f`, `ctrl+1`..`ctrl+9`, and any printable character typed
/// without Ctrl/Alt/Win. Printable text prefers `key_char` (so a
/// layout's actual typed character wins) and falls back to a
/// single-character `key`. Chords with Ctrl/Alt/Win that are not
/// listed above are `Ignore`, never typed.
pub fn map_key_down(keystroke: &gpui::Keystroke) -> DesktopKeyAction {
    let key = keystroke.key.to_ascii_lowercase();
    let modifiers = &keystroke.modifiers;
    match key.as_str() {
        "escape" | "esc" => return DesktopKeyAction::Escape,
        "enter" | "return" => return DesktopKeyAction::Activate,
        "backspace" => return DesktopKeyAction::Backspace,
        "up" => return DesktopKeyAction::Up,
        "down" => return DesktopKeyAction::Down,
        "tab" => {
            return if modifiers.shift {
                DesktopKeyAction::ShiftTab
            } else {
                DesktopKeyAction::QuickAi
            };
        }
        _ => {}
    }
    if modifiers.control {
        return match key.as_str() {
            "k" => DesktopKeyAction::ToggleActions,
            "," => DesktopKeyAction::OpenSettings,
            "f" => DesktopKeyAction::ToggleFavorite,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                DesktopKeyAction::JumpTo(key.as_bytes()[0] - b'0')
            }
            _ => DesktopKeyAction::Ignore,
        };
    }
    if modifiers.alt || modifiers.platform {
        return DesktopKeyAction::Ignore;
    }
    if let Some(ch) = printable_text(keystroke) {
        return DesktopKeyAction::Type(ch);
    }
    DesktopKeyAction::Ignore
}

/// The printable text a modifier-clean keystroke types, if any.
fn printable_text(keystroke: &gpui::Keystroke) -> Option<String> {
    if let Some(ch) = keystroke.key_char.as_deref() {
        if !ch.is_empty() && ch.chars().all(is_printable) {
            return Some(ch.to_owned());
        }
        return None;
    }
    if keystroke.key == "space" {
        return Some(" ".to_owned());
    }
    let key = keystroke.key.as_str();
    if key.chars().count() == 1 {
        let ch = key.chars().next().expect("count is one");
        if is_printable(ch) {
            return Some(key.to_owned());
        }
    }
    None
}

/// Whether `c` may be typed into the query (not a control char).
fn is_printable(c: char) -> bool {
    !c.is_control()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn plain(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_owned(),
            key_char: Some(key.to_owned()),
        }
    }

    fn plain_no_char(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn ctrl(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn shift(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                shift: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        }
    }

    #[test]
    fn typing_maps_key_char_and_single_keys() {
        assert_eq!(
            map_key_down(&plain("a")),
            DesktopKeyAction::Type("a".to_owned())
        );
        assert_eq!(
            map_key_down(&plain_no_char("b")),
            DesktopKeyAction::Type("b".to_owned())
        );
        // Keystroke with key_char carrying the typed char wins.
        let typed = Keystroke {
            modifiers: Modifiers::none(),
            key: "a".to_owned(),
            key_char: Some("A".to_owned()),
        };
        assert_eq!(map_key_down(&typed), DesktopKeyAction::Type("A".to_owned()));
        let space = Keystroke {
            modifiers: Modifiers::none(),
            key: "space".to_owned(),
            key_char: Some(" ".to_owned()),
        };
        assert_eq!(map_key_down(&space), DesktopKeyAction::Type(" ".to_owned()));
        // Ctrl chords never type.
        assert_eq!(map_key_down(&ctrl("a")), DesktopKeyAction::Ignore);
    }

    #[test]
    fn backspace_and_navigation_map_cleanly() {
        assert_eq!(
            map_key_down(&plain("backspace")),
            DesktopKeyAction::Backspace
        );
        assert_eq!(map_key_down(&plain("up")), DesktopKeyAction::Up);
        assert_eq!(map_key_down(&plain("down")), DesktopKeyAction::Down);
        // DESK-03: Tab toggles Quick AI; Shift+Tab still navigates.
        assert_eq!(map_key_down(&plain("tab")), DesktopKeyAction::QuickAi);
        assert_eq!(map_key_down(&shift("tab")), DesktopKeyAction::ShiftTab);
        // Shift+letter still types (only Ctrl/Alt/Win block typing).
        assert_eq!(
            map_key_down(&shift("a")),
            DesktopKeyAction::Type("a".to_owned())
        );
    }

    #[test]
    fn quick_ai_state_toggles_prefills_and_edits() {
        let mut state = QuickAiState::new();
        assert!(!state.is_active());
        assert!(state.model_label().contains("gpt-4o-mini"));
        state.enter("hello");
        assert!(state.is_active());
        assert_eq!(state.prompt, "hello");
        state.push_text(" world");
        assert_eq!(state.prompt, "hello world");
        assert!(state.pop_char());
        assert_eq!(state.prompt, "hello worl");
        state.exit();
        assert!(!state.is_active());
    }

    #[test]
    fn quick_ai_without_key_shows_setup_prompt_offline() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let session = QuickAiSession::new(ModelRef::new("openai", "gpt-4o-mini"));
        // Dry-run CredentialManagerStore reports no key, so this never
        // touches the network: a clear BYOK setup message instead.
        let err = run_quick_ai("hello", &session).expect_err("no key in dry-run");
        assert!(err.contains("No API key"), "setup prompt: {err}");
        assert!(
            err.contains("Settings"),
            "setup prompt points at Settings: {err}"
        );
        assert_eq!(
            run_quick_ai("   ", &session).expect_err("empty prompt"),
            "Type a question first, then press Enter."
        );
        // Async submit on an empty prompt stays offline and sets the hint.
        let shared = Arc::new(Mutex::new(QuickAiState::new()));
        submit_quick_ai(Arc::clone(&shared));
        let guard = shared.lock().expect("lock");
        assert!(guard.status.contains("Type a question"));
        assert!(!guard.pending);
        drop(guard);
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn escape_ctrl_k_ctrl_comma_ctrl_f_map_cleanly() {
        assert_eq!(map_key_down(&plain("escape")), DesktopKeyAction::Escape);
        assert_eq!(map_key_down(&ctrl("k")), DesktopKeyAction::ToggleActions);
        assert_eq!(map_key_down(&ctrl(",")), DesktopKeyAction::OpenSettings);
        assert_eq!(map_key_down(&ctrl("f")), DesktopKeyAction::ToggleFavorite);
        // Unknown Ctrl chords are ignored, not typed.
        assert_eq!(map_key_down(&ctrl("x")), DesktopKeyAction::Ignore);
    }

    #[test]
    fn enter_and_ctrl_digits_map_cleanly() {
        assert_eq!(map_key_down(&plain("enter")), DesktopKeyAction::Activate);
        assert_eq!(map_key_down(&plain("return")), DesktopKeyAction::Activate);
        for (key, n) in [("1", 1), ("5", 5), ("9", 9)] {
            assert_eq!(
                map_key_down(&ctrl(key)),
                DesktopKeyAction::JumpTo(n),
                "ctrl+{key}"
            );
        }
        // Plain digits still type.
        assert_eq!(
            map_key_down(&plain_no_char("3")),
            DesktopKeyAction::Type("3".to_owned())
        );
    }

    #[test]
    fn enter_dispatch_is_dry_run_safe_and_toasts() {
        // `ZUG_DRY_RUN=1` guard: the executor's platform calls are
        // recorded, never run, so this test proves Enter dispatch
        // headlessly without touching the host.
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let catalog = Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test());
        let mut ctx = crate::desktop_exec::DesktopExecContext::new(Arc::clone(&catalog));
        // Calculator copy stays open and toasts; unknown fails.
        let outcome = crate::desktop_exec::execute_desktop_row("__zug_calculator", "2+2", &mut ctx);
        assert_eq!(
            outcome,
            crate::desktop_exec::ExecOutcome::Executed {
                toast: "Copied: 4".to_owned(),
                hide_launcher: false,
            }
        );
        assert!(matches!(
            crate::desktop_exec::execute_desktop_row("no-such-row", "", &mut ctx),
            crate::desktop_exec::ExecOutcome::Failed(_)
        ));
        assert_eq!(map_key_down(&plain("enter")), DesktopKeyAction::Activate);
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }
}
