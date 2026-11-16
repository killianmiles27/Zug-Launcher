//! SRCH-08 — Command arguments (up to 3).
//!
//! Raycast parity (`docs/spec/features/SRCH-08.md`): Text, password and
//! dropdown arguments inline in the search bar; `←`/`→` move between
//! them. Same; `Tab` also moves between args when an arg is focused
//! (`Tab` goes to Quick AI only from the plain query).
//!
//! * [`CommandArg`] — one inline argument: [`ArgKind::Text`] (plain text),
//!   [`ArgKind::Password`] (masked, never logged in plaintext) or
//!   [`ArgKind::Dropdown`] (a finite [`CommandArg::options`] list).
//! * [`ArgsSession`] — the focus + values model the shell renders: at most
//!   [`MAX_ARGS`] (3) args, values per arg, and a [`Focus`] (plain query,
//!   one arg, or Quick AI). `handle_tab` implements the spec rule exactly:
//!   from the plain query it goes to Quick AI; from an arg it moves to
//!   the next arg and never reaches Quick AI.
//! * `Left`/`Right` wrap between args; `Tab` from the last arg wraps to
//!   the first arg (never to Quick AI). Dropdowns cycle with
//!   [`ArgsSession::cycle_dropdown`]; password display is masked with
//!   [`ArgsSession::display_value`].
//!
//! No wall-clock reads, no UI: the coordinator renders the search bar from
//! `defs` + `values` + `focus` and routes keys through the handlers.

use std::fmt;

/// Maximum inline arguments per command (spec: up to 3).
pub const MAX_ARGS: usize = 3;

/// The kind of an inline command argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArgKind {
    /// Plain text input.
    Text,
    /// Password input (masked display, see
    /// [`ArgsSession::display_value`]).
    Password,
    /// A finite option list; the value is one of
    /// [`CommandArg::options`].
    Dropdown,
}

impl ArgKind {
    /// Stable label (`"text"` / `"password"` / `"dropdown"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Password => "password",
            Self::Dropdown => "dropdown",
        }
    }

    /// `true` for [`ArgKind::Password`].
    pub fn is_password(self) -> bool {
        matches!(self, Self::Password)
    }

    /// `true` for [`ArgKind::Dropdown`].
    pub fn is_dropdown(self) -> bool {
        matches!(self, Self::Dropdown)
    }
}

impl fmt::Display for ArgKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One inline command argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandArg {
    /// Argument name shown before the input (`"query"`, `"path"`, …).
    pub name: String,
    /// Hint shown when the value is empty.
    pub placeholder: String,
    /// Text / password / dropdown.
    pub kind: ArgKind,
    /// Whether an empty value blocks submission.
    pub required: bool,
    /// Dropdown options (empty for non-dropdown kinds).
    pub options: Vec<String>,
    /// Initial value (empty means unset).
    pub default_value: Option<String>,
}

impl CommandArg {
    /// A text argument named `name` with `placeholder` hint.
    pub fn text(name: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            placeholder: placeholder.into(),
            kind: ArgKind::Text,
            required: false,
            options: Vec::new(),
            default_value: None,
        }
    }

    /// A password argument named `name` with `placeholder` hint.
    pub fn password(name: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            placeholder: placeholder.into(),
            kind: ArgKind::Password,
            required: false,
            options: Vec::new(),
            default_value: None,
        }
    }

    /// A dropdown argument named `name` with `options` to choose from.
    pub fn dropdown(name: impl Into<String>, options: impl IntoIterator<Item = String>) -> Self {
        Self {
            name: name.into(),
            placeholder: String::new(),
            kind: ArgKind::Dropdown,
            required: false,
            options: options.into_iter().collect(),
            default_value: None,
        }
    }

    /// Builder: required flag.
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Builder: placeholder (dropdowns render the current option instead).
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Builder: dropdown options (replaces any existing list).
    pub fn options(mut self, options: impl IntoIterator<Item = String>) -> Self {
        self.options = options.into_iter().collect();
        self
    }

    /// Builder: initial value.
    pub fn default_value(mut self, value: impl Into<String>) -> Self {
        self.default_value = Some(value.into());
        self
    }

    /// `true` when this arg requires a non-empty value.
    pub fn is_required(&self) -> bool {
        self.required
    }

    /// `true` for password args (masked display).
    pub fn is_password(&self) -> bool {
        self.kind.is_password()
    }

    /// `true` for dropdown args.
    pub fn is_dropdown(&self) -> bool {
        self.kind.is_dropdown()
    }
}

/// Where focus lives in the search bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The plain query input (no arg focused).
    PlainQuery,
    /// Argument `index` is focused (`0..defs.len()`).
    Arg(usize),
    /// Quick AI is focused (reached by `Tab` from the plain query only).
    QuickAi,
}

impl Focus {
    /// Stable label for state dumps (`"plain"` / `"arg:0"` / `"quick-ai"`).
    pub fn label(self) -> String {
        match self {
            Self::PlainQuery => "plain".to_owned(),
            Self::Arg(index) => format!("arg:{index}"),
            Self::QuickAi => "quick-ai".to_owned(),
        }
    }
}

/// Which direction a focus move goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Next,
    Prev,
}

/// What one `Tab` press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabOutcome {
    /// Moved to the next argument (`index`).
    NextArg(usize),
    /// Reached Quick AI (only from the plain query).
    QuickAi,
    /// Nothing moved (single arg in place, or no args while plain).
    Stayed,
}

/// Argument-session errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgsError {
    /// More than [`MAX_ARGS`] args were supplied.
    TooManyArgs(usize),
    /// A dropdown arg has no options.
    DropdownNeedsOptions(String),
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyArgs(count) => {
                write!(f, "too many command args: {count} > {MAX_ARGS}")
            }
            Self::DropdownNeedsOptions(name) => {
                write!(f, "dropdown arg {name:?} needs at least one option")
            }
        }
    }
}

impl std::error::Error for ArgsError {}

/// One command's inline-argument session: defs, values and focus.
///
/// Focus starts on [`Focus::PlainQuery`]. `Left`/`Right` move between args
/// (wrapping); `Tab` from the plain query goes to [`Focus::QuickAi`], from
/// an arg it moves to the next arg and never to Quick AI (spec rule). The
/// shell renders `defs`/`values`/`focus` and routes keys here.
#[derive(Clone, Debug, PartialEq)]
pub struct ArgsSession {
    defs: Vec<CommandArg>,
    values: Vec<String>,
    focus: Focus,
}

impl ArgsSession {
    /// A session for `defs` (at most [`MAX_ARGS`]).
    ///
    /// Dropdown defs must carry at least one option, and any
    /// `default_value` for a dropdown must be one of its options (invalid
    /// defaults are dropped). Returns [`ArgsError`] when the shape is
    /// illegal.
    pub fn new(defs: Vec<CommandArg>) -> Result<Self, ArgsError> {
        if defs.len() > MAX_ARGS {
            return Err(ArgsError::TooManyArgs(defs.len()));
        }
        for def in &defs {
            if def.is_dropdown() && def.options.is_empty() {
                return Err(ArgsError::DropdownNeedsOptions(def.name.clone()));
            }
        }
        let values: Vec<String> = defs
            .iter()
            .map(|def| match &def.default_value {
                Some(value) if def.is_dropdown() && def.options.contains(value) => value.clone(),
                Some(value) if !def.is_dropdown() => value.clone(),
                _ => {
                    if def.is_dropdown() {
                        def.options.first().cloned().unwrap_or_default()
                    } else {
                        String::new()
                    }
                }
            })
            .collect();
        Ok(Self {
            defs,
            values,
            focus: Focus::PlainQuery,
        })
    }

    /// The argument definitions.
    pub fn defs(&self) -> &[CommandArg] {
        &self.defs
    }

    /// The raw values, one per def (passwords in plaintext — masked only
    /// for display via [`ArgsSession::display_value`]).
    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// Where focus lives.
    pub fn focus(&self) -> Focus {
        self.focus
    }

    /// The focused argument index, if an arg is focused.
    pub fn focused_arg_index(&self) -> Option<usize> {
        match self.focus {
            Focus::Arg(index) => Some(index),
            Focus::PlainQuery | Focus::QuickAi => None,
        }
    }

    /// Sets the value of arg `index` (out-of-range is ignored).
    pub fn set_value(&mut self, index: usize, value: impl Into<String>) {
        if let Some(slot) = self.values.get_mut(index) {
            *slot = value.into();
        }
    }

    /// The raw value of arg `index`, if it exists.
    pub fn value(&self, index: usize) -> Option<&str> {
        self.values.get(index).map(String::as_str)
    }

    /// Display text for arg `index`: masked dots for passwords (one dot
    /// per character), the placeholder when empty, else the raw value.
    /// Out-of-range returns an empty string.
    pub fn display_value(&self, index: usize) -> String {
        let Some(def) = self.defs.get(index) else {
            return String::new();
        };
        let Some(raw) = self.values.get(index) else {
            return String::new();
        };
        if def.is_password() {
            if raw.is_empty() {
                return def.placeholder.clone();
            }
            return "•".repeat(raw.chars().count().max(1));
        }
        if raw.is_empty() {
            def.placeholder.clone()
        } else {
            raw.clone()
        }
    }

    /// Focuses argument `index` (clamped to the nearest valid arg;
    /// no-args makes this a plain-query focus).
    pub fn focus_arg(&mut self, index: usize) {
        if self.defs.is_empty() {
            self.focus = Focus::PlainQuery;
        } else {
            let clamped = index.min(self.defs.len() - 1);
            self.focus = Focus::Arg(clamped);
        }
    }

    /// Focuses the plain query input.
    pub fn focus_plain(&mut self) {
        self.focus = Focus::PlainQuery;
    }

    /// Focuses Quick AI (the `Tab` target from the plain query).
    pub fn focus_quick_ai(&mut self) {
        self.focus = Focus::QuickAi;
    }

    /// Moves focus by `direction` between args, wrapping at both ends.
    ///
    /// From the plain query or Quick AI, `Next` focuses arg 0 and `Prev`
    /// focuses the last arg. With no args this stays on the plain query.
    /// Returns the newly focused arg index, if any.
    pub fn shift(&mut self, direction: Direction) -> Option<usize> {
        if self.defs.is_empty() {
            self.focus = Focus::PlainQuery;
            return None;
        }
        let next = match self.focus {
            Focus::PlainQuery | Focus::QuickAi => match direction {
                Direction::Next => 0,
                Direction::Prev => self.defs.len() - 1,
            },
            Focus::Arg(index) => match direction {
                Direction::Next => (index + 1) % self.defs.len(),
                Direction::Prev => {
                    if index == 0 {
                        self.defs.len() - 1
                    } else {
                        index - 1
                    }
                }
            },
        };
        self.focus = Focus::Arg(next);
        Some(next)
    }

    /// `→` / `←` between args (see [`ArgsSession::shift`]).
    pub fn handle_arrow(&mut self, direction: Direction) -> Option<usize> {
        self.shift(direction)
    }

    /// One `Tab` press under the spec rule:
    ///
    /// * plain query → Quick AI (returns [`TabOutcome::QuickAi`]),
    /// * an arg → the next arg (wrapping; [`TabOutcome::NextArg`]),
    /// * no args while plain → stays (no wrap to Quick AI — with no args
    ///   the shell treats `Tab` as Quick AI, so this also returns
    ///   [`TabOutcome::QuickAi`] so the outcome is explicit).
    ///
    /// `Tab` from an arg never reaches Quick AI.
    pub fn handle_tab(&mut self) -> TabOutcome {
        match self.focus {
            Focus::PlainQuery => {
                self.focus = Focus::QuickAi;
                TabOutcome::QuickAi
            }
            Focus::QuickAi => {
                // Already on Quick AI: stay.
                TabOutcome::QuickAi
            }
            Focus::Arg(index) => {
                if self.defs.is_empty() {
                    self.focus = Focus::PlainQuery;
                    return TabOutcome::Stayed;
                }
                let next = (index + 1) % self.defs.len();
                self.focus = Focus::Arg(next);
                TabOutcome::NextArg(next)
            }
        }
    }

    /// Cycles the dropdown at `index` forward (`true`) or backward,
    /// returning the newly selected option.
    pub fn cycle_dropdown(&mut self, index: usize, forward: bool) -> Option<String> {
        let def = self.defs.get(index)?;
        if !def.is_dropdown() || def.options.is_empty() {
            return None;
        }
        let current = self.values.get(index).map(String::as_str).unwrap_or("");
        let at = def
            .options
            .iter()
            .position(|option| option == current)
            .unwrap_or(0);
        let next = if forward {
            (at + 1) % def.options.len()
        } else if at == 0 {
            def.options.len() - 1
        } else {
            at - 1
        };
        let selected = def.options[next].clone();
        if let Some(slot) = self.values.get_mut(index) {
            *slot = selected.clone();
        }
        Some(selected)
    }

    /// Indices of required args whose value is still empty.
    pub fn missing_required(&self) -> Vec<usize> {
        self.defs
            .iter()
            .enumerate()
            .filter(|(index, def)| {
                def.is_required()
                    && self
                        .values
                        .get(*index)
                        .is_none_or(|value| value.trim().is_empty())
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// `true` when every required arg has a non-empty value.
    pub fn is_complete(&self) -> bool {
        self.missing_required().is_empty()
    }

    /// Clears every value back to its default and focuses the plain query.
    pub fn reset(&mut self) {
        for (index, def) in self.defs.iter().enumerate() {
            let value = match &def.default_value {
                Some(value) if def.is_dropdown() && def.options.contains(value) => value.clone(),
                Some(value) if !def.is_dropdown() => value.clone(),
                _ => {
                    if def.is_dropdown() {
                        def.options.first().cloned().unwrap_or_default()
                    } else {
                        String::new()
                    }
                }
            };
            if let Some(slot) = self.values.get_mut(index) {
                *slot = value;
            }
        }
        self.focus = Focus::PlainQuery;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_arg_defs() -> Vec<CommandArg> {
        vec![
            CommandArg::text("title", "Report title").required(true),
            CommandArg::password("password", "Enter password").required(true),
            CommandArg::dropdown(
                "format",
                ["pdf".to_owned(), "csv".to_owned(), "json".to_owned()],
            ),
        ]
    }

    #[test]
    fn at_most_three_args_and_dropdowns_need_options() {
        let four = (0..4)
            .map(|i| CommandArg::text(format!("arg{i}"), "hint"))
            .collect::<Vec<_>>();
        assert_eq!(ArgsSession::new(four), Err(ArgsError::TooManyArgs(4)));
        let bad = vec![CommandArg::dropdown("format", Vec::<String>::new())];
        assert!(matches!(
            ArgsSession::new(bad),
            Err(ArgsError::DropdownNeedsOptions(name)) if name == "format"
        ));
        let ok = ArgsSession::new(three_arg_defs()).expect("three args are legal");
        assert_eq!(ok.defs().len(), 3);
        assert_eq!(ok.focus(), Focus::PlainQuery);
        assert_eq!(
            ok.value(2),
            Some("pdf"),
            "dropdown defaults to first option"
        );
    }

    #[test]
    fn left_right_moves_between_args_and_wraps() {
        let mut session = ArgsSession::new(three_arg_defs()).unwrap();
        assert_eq!(session.handle_arrow(Direction::Next), Some(0));
        assert_eq!(session.handle_arrow(Direction::Next), Some(1));
        assert_eq!(session.handle_arrow(Direction::Next), Some(2));
        // Wraps past the last arg back to the first.
        assert_eq!(session.handle_arrow(Direction::Next), Some(0));
        // Prev from arg 0 wraps to the last arg.
        assert_eq!(session.handle_arrow(Direction::Prev), Some(2));
        assert_eq!(session.focused_arg_index(), Some(2));
        assert_eq!(session.focus().label(), "arg:2");
    }

    #[test]
    fn tab_from_plain_goes_to_quick_ai_but_tab_from_arg_stays_in_args() {
        let mut session = ArgsSession::new(three_arg_defs()).unwrap();
        assert_eq!(session.handle_tab(), TabOutcome::QuickAi);
        assert_eq!(session.focus(), Focus::QuickAi);
        // From Quick AI, Tab stays on Quick AI (no args entered silently).
        assert_eq!(session.handle_tab(), TabOutcome::QuickAi);
        // Enter the args and prove Tab cycles args, never Quick AI.
        session.focus_arg(0);
        assert_eq!(session.handle_tab(), TabOutcome::NextArg(1));
        assert_eq!(session.handle_tab(), TabOutcome::NextArg(2));
        assert_eq!(session.handle_tab(), TabOutcome::NextArg(0));
        assert_eq!(session.focused_arg_index(), Some(0));
        assert_ne!(session.focus(), Focus::QuickAi);
    }

    #[test]
    fn password_is_masked_and_dropdown_cycles() {
        let mut session = ArgsSession::new(three_arg_defs()).unwrap();
        session.set_value(1, "s3cret");
        assert_eq!(session.value(1), Some("s3cret"));
        assert_eq!(session.display_value(1), "••••••");
        session.set_value(0, "Q3 report");
        assert_eq!(session.display_value(0), "Q3 report");

        assert_eq!(session.cycle_dropdown(2, true), Some("csv".to_owned()));
        assert_eq!(session.cycle_dropdown(2, true), Some("json".to_owned()));
        assert_eq!(session.cycle_dropdown(2, true), Some("pdf".to_owned()));
        assert_eq!(session.cycle_dropdown(2, false), Some("json".to_owned()));
        assert_eq!(
            session.cycle_dropdown(0, true),
            None,
            "text is not a dropdown"
        );
        assert_eq!(session.display_value(99), "");
    }

    #[test]
    fn required_args_gate_completion_and_reset_restores_defaults() {
        let mut session = ArgsSession::new(three_arg_defs()).unwrap();
        assert_eq!(session.missing_required(), vec![0, 1]);
        assert!(!session.is_complete());
        session.set_value(0, "  ");
        assert!(!session.is_complete(), "blank counts as empty");
        session.set_value(0, "Q3 report");
        session.set_value(1, "hunter2");
        assert!(session.is_complete());
        session.focus_arg(2);
        session.reset();
        assert_eq!(session.focus(), Focus::PlainQuery);
        assert_eq!(session.value(0), Some(""));
        assert_eq!(session.value(2), Some("pdf"));
        assert_eq!(session.display_value(1), "Enter password");
    }
}
