//! AI Commands (AI-08): prompt templates with `{selection}`,
//! `{clipboard}`, `{argument}`, `{browser-tab}` substitution, a
//! per-command model override + output mode, and 20 built-in commands.
//!
//! A command is data: [`AiCommand`] carries the template, the
//! [`OutputMode`] (`ReplaceSelection` pastes over the selection, `QuickAi`
//! shows the answer in Quick AI, `Copy` puts it on the clipboard) and an
//! optional [`ModelRef`] override. [`render_template`] substitutes
//! [`TemplateContext`] values (unknown placeholders pass through verbatim
//! so a draft template never corrupts), [`builtin_commands`] ships the 20
//! Raycast-parity built-ins, and [`resolve_model`] layers the command
//! override over [`AiDefaults`] (AI-04).
//!
//! Pure and offline: templates and contexts are strings, so unit tests
//! assert on exact rendered prompts.

use crate::picker::{AiDefaults, ModelRef, Surface};

/// Where a command's answer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputMode {
    /// Replaces the selection in place (paste-replace).
    ReplaceSelection,
    /// Shows the answer stream in Quick AI.
    QuickAi,
    /// Copies the answer to the clipboard.
    Copy,
}

impl OutputMode {
    /// Stable string for logs / settings.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReplaceSelection => "replace-selection",
            Self::QuickAi => "quick-ai",
            Self::Copy => "copy",
        }
    }
}

/// One AI command: a prompt template plus routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiCommand {
    /// Stable slug (`"fix-grammar"`), unique across built-ins.
    pub id: String,
    /// Display title (`"Fix Grammar"`).
    pub title: String,
    /// Short picker description.
    pub description: String,
    /// Prompt template with `{selection}` etc. placeholders.
    pub prompt_template: String,
    /// Where the answer goes.
    pub output_mode: OutputMode,
    /// Per-command model override (`None` = resolve via [`AiDefaults`]).
    pub model: Option<ModelRef>,
}

/// Template substitution values for one invocation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TemplateContext {
    /// The selected text (`{selection}`).
    pub selection: String,
    /// The clipboard text (`{clipboard}`).
    pub clipboard: String,
    /// The command argument (`{argument}`).
    pub argument: String,
    /// The active browser tab title/URL (`{browser-tab}`).
    pub browser_tab: String,
}

/// The placeholders [`render_template`] understands.
pub const PLACEHOLDERS: [&str; 4] = ["{selection}", "{clipboard}", "{argument}", "{browser-tab}"];

/// Renders `template` with `ctx` values. `{browser_tab}` is accepted as an
/// alias for `{browser-tab}`; unknown `{...}` sequences pass through
/// verbatim.
pub fn render_template(template: &str, ctx: &TemplateContext) -> String {
    template
        .replace("{selection}", &ctx.selection)
        .replace("{clipboard}", &ctx.clipboard)
        .replace("{argument}", &ctx.argument)
        .replace("{browser-tab}", &ctx.browser_tab)
        .replace("{browser_tab}", &ctx.browser_tab)
}

/// Which of [`PLACEHOLDERS`] appear in `template`, in placeholder order.
pub fn placeholders_in(template: &str) -> Vec<&'static str> {
    PLACEHOLDERS
        .iter()
        .filter(|placeholder| template.contains(**placeholder))
        .copied()
        .collect()
}

/// The 20 built-in AI commands (Raycast parity set).
///
/// Each entry is a data row: title/description/prompt plus an output mode
/// and (where it matters) a model override. The vector order is the picker
/// order; ids are stable slugs.
pub fn builtin_commands() -> Vec<AiCommand> {
    vec![
        AiCommand {
            id: "fix-grammar".to_owned(),
            title: "Fix Grammar".to_owned(),
            description: "Fix grammar and spelling, keep the tone.".to_owned(),
            prompt_template: "Fix the grammar and spelling in the following text. Return only the corrected text.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "improve-writing".to_owned(),
            title: "Improve Writing".to_owned(),
            description: "Rewrite for clarity and flow.".to_owned(),
            prompt_template: "Improve the clarity and flow of the following text without changing its meaning.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "summarize".to_owned(),
            title: "Summarize".to_owned(),
            description: "Summarize to {argument} key points.".to_owned(),
            prompt_template: "Summarize the following text in {argument} key points. Be concise.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "explain-code".to_owned(),
            title: "Explain Code".to_owned(),
            description: "Explain what this code does.".to_owned(),
            prompt_template: "Explain what the following code does. Cover purpose, inputs, outputs and pitfalls.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "make-shorter".to_owned(),
            title: "Make Shorter".to_owned(),
            description: "Condense without losing meaning.".to_owned(),
            prompt_template: "Make the following text shorter, keeping every key fact.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "make-longer".to_owned(),
            title: "Make Longer".to_owned(),
            description: "Expand with useful detail.".to_owned(),
            prompt_template: "Expand the following text with useful detail. Do not invent facts beyond the source.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "change-tone".to_owned(),
            title: "Change Tone".to_owned(),
            description: "Rewrite in a {argument} tone.".to_owned(),
            prompt_template: "Rewrite the following text in a {argument} tone.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "translate".to_owned(),
            title: "Translate".to_owned(),
            description: "Translate to {argument}.".to_owned(),
            prompt_template: "Translate the following text into {argument}. Return only the translation.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "proofread".to_owned(),
            title: "Proofread".to_owned(),
            description: "Proofread for typos and punctuation.".to_owned(),
            prompt_template: "Proofread the following text for typos, grammar and punctuation. Return only the corrected text.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "paraphrase".to_owned(),
            title: "Paraphrase".to_owned(),
            description: "Restate in different words.".to_owned(),
            prompt_template: "Paraphrase the following text in different words, preserving meaning and tone.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "simplify".to_owned(),
            title: "Simplify".to_owned(),
            description: "Plain-language rewrite.".to_owned(),
            prompt_template: "Rewrite the following text in plain, simple language.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "expand".to_owned(),
            title: "Expand".to_owned(),
            description: "Add examples and elaboration.".to_owned(),
            prompt_template: "Expand the following text: add examples and elaboration that follow from it.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "refactor-code".to_owned(),
            title: "Refactor Code".to_owned(),
            description: "Refactor this code, same behaviour.".to_owned(),
            prompt_template: "Refactor the following code for readability without changing behaviour. Explain each change briefly.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "write-tests".to_owned(),
            title: "Write Tests".to_owned(),
            description: "Generate tests for this code.".to_owned(),
            prompt_template: "Write unit tests for the following code. Cover happy paths and edge cases.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "brainstorm".to_owned(),
            title: "Brainstorm".to_owned(),
            description: "Ideas about {argument}.".to_owned(),
            prompt_template: "Brainstorm ideas about {argument}. Use {clipboard} as background. Return a numbered list.".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "extract-actions".to_owned(),
            title: "Extract Action Items".to_owned(),
            description: "Pull action items from these notes.".to_owned(),
            prompt_template: "Extract every action item from the following notes. One per line, with owners when stated.\n\n{selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "draft-email".to_owned(),
            title: "Draft Email".to_owned(),
            description: "Draft an email about {argument}.".to_owned(),
            prompt_template: "Draft a short professional email about {argument}. Tone: {browser-tab} is context the recipient knows. Return subject + body.".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
        AiCommand {
            id: "create-title".to_owned(),
            title: "Create Title".to_owned(),
            description: "Five title options for this text.".to_owned(),
            prompt_template: "Write 5 title options for the following text. One per line.\n\n{selection}".to_owned(),
            output_mode: OutputMode::Copy,
            model: None,
        },
        AiCommand {
            id: "professionalize".to_owned(),
            title: "Professionalize".to_owned(),
            description: "Business-polish this text.".to_owned(),
            prompt_template: "Rewrite the following text in a polished, professional tone.\n\n{selection}".to_owned(),
            output_mode: OutputMode::ReplaceSelection,
            model: None,
        },
        AiCommand {
            id: "summarize-tab".to_owned(),
            title: "Summarize Tab".to_owned(),
            description: "Summarize the active browser tab.".to_owned(),
            prompt_template: "Summarize what the active browser tab (title/URL below) is about in 3 bullet points.\n\nTab: {browser-tab}\n\nSelection: {selection}".to_owned(),
            output_mode: OutputMode::QuickAi,
            model: None,
        },
    ]
}

/// Looks up one built-in by slug.
pub fn builtin_by_id(id: &str) -> Option<AiCommand> {
    builtin_commands()
        .into_iter()
        .find(|command| command.id == id)
}

/// Resolves the model for `command`: the command's own override wins,
/// else the per-surface defaults ([`AiDefaults::resolve`]), else nothing.
pub fn resolve_model(command: &AiCommand, defaults: &AiDefaults) -> Option<ModelRef> {
    if let Some(reference) = command.model.clone() {
        if reference.is_set() {
            return Some(reference);
        }
    }
    defaults.resolve(&Surface::AiCommand(command.id.clone()))
}

/// A command invocation ready to run: rendered prompt + routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedCommand {
    /// The command that was rendered.
    pub command: AiCommand,
    /// The substituted prompt text.
    pub prompt: String,
    /// Where the answer goes.
    pub output_mode: OutputMode,
    /// Resolved model, if configured.
    pub model: Option<ModelRef>,
}

/// Renders `command` with `ctx` and resolves its model via `defaults`.
pub fn render_command(
    command: &AiCommand,
    ctx: &TemplateContext,
    defaults: &AiDefaults,
) -> RenderedCommand {
    RenderedCommand {
        command: command.clone(),
        prompt: render_template(&command.prompt_template, ctx),
        output_mode: command.output_mode,
        model: resolve_model(command, defaults),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> TemplateContext {
        TemplateContext {
            selection: "hello  world".to_owned(),
            clipboard: "clip text".to_owned(),
            argument: "3".to_owned(),
            browser_tab: "Zug — docs".to_owned(),
        }
    }

    #[test]
    fn substitutes_all_four_placeholders_and_alias() {
        let ctx = context();
        assert_eq!(render_template("a {selection} b", &ctx), "a hello  world b");
        assert_eq!(render_template("c {clipboard}", &ctx), "c clip text");
        assert_eq!(render_template("d {argument}", &ctx), "d 3");
        assert_eq!(render_template("e {browser-tab}", &ctx), "e Zug — docs");
        assert_eq!(render_template("e {browser_tab}", &ctx), "e Zug — docs");
        assert_eq!(
            render_template("{selection}|{clipboard}|{argument}|{browser-tab}", &ctx),
            "hello  world|clip text|3|Zug — docs"
        );
    }

    #[test]
    fn unknown_placeholders_pass_through_verbatim() {
        let ctx = context();
        assert_eq!(
            render_template("keep {user} and {draft}", &ctx),
            "keep {user} and {draft}"
        );
        assert_eq!(render_template("", &ctx), "");
    }

    #[test]
    fn placeholders_in_reports_present_in_order() {
        assert_eq!(placeholders_in("{selection}"), vec!["{selection}"]);
        assert_eq!(
            placeholders_in("{browser-tab} {selection}"),
            vec!["{selection}", "{browser-tab}"]
        );
        assert!(placeholders_in("no placeholders").is_empty());
    }

    #[test]
    fn ships_exactly_twenty_unique_builtins() {
        let commands = builtin_commands();
        assert_eq!(commands.len(), 20, "spec ships 20");
        let mut ids: Vec<&str> = commands.iter().map(|command| command.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 20, "ids are unique");
        for required in [
            "fix-grammar",
            "improve-writing",
            "summarize",
            "explain-code",
            "make-shorter",
            "make-longer",
            "change-tone",
            "translate",
        ] {
            assert!(
                commands.iter().any(|command| command.id == required),
                "missing {required}"
            );
        }
        for command in &commands {
            assert!(!command.title.is_empty());
            assert!(!command.prompt_template.is_empty());
        }
        // Every output mode is exercised somewhere.
        assert!(commands
            .iter()
            .any(|command| command.output_mode == OutputMode::ReplaceSelection));
        assert!(commands
            .iter()
            .any(|command| command.output_mode == OutputMode::QuickAi));
        assert!(commands
            .iter()
            .any(|command| command.output_mode == OutputMode::Copy));
    }

    #[test]
    fn builtin_lookup_and_output_mode_strings() {
        let fix = builtin_by_id("fix-grammar").expect("fix-grammar built-in");
        assert_eq!(fix.output_mode, OutputMode::ReplaceSelection);
        assert_eq!(fix.output_mode.as_str(), "replace-selection");
        assert_eq!(OutputMode::QuickAi.as_str(), "quick-ai");
        assert_eq!(OutputMode::Copy.as_str(), "copy");
        assert!(builtin_by_id("missing").is_none());
    }

    #[test]
    fn render_command_wires_prompt_mode_and_model() {
        let summarize = builtin_by_id("summarize").unwrap();
        let mut defaults = AiDefaults::default();
        defaults.commands.insert(
            "summarize".to_owned(),
            ModelRef::new("openai", "gpt-4o-mini"),
        );
        let rendered = render_command(&summarize, &context(), &defaults);
        assert!(rendered.prompt.contains("hello  world"));
        assert!(rendered.prompt.contains('3'));
        assert_eq!(rendered.output_mode, OutputMode::QuickAi);
        assert_eq!(rendered.model, Some(ModelRef::new("openai", "gpt-4o-mini")));
    }

    #[test]
    fn command_model_override_beats_defaults() {
        let mut command = builtin_by_id("fix-grammar").unwrap();
        command.model = Some(ModelRef::new("anthropic", "claude-haiku"));
        let mut defaults = AiDefaults::default();
        defaults
            .commands
            .insert("fix-grammar".to_owned(), ModelRef::new("openai", "gpt-4o"));
        assert_eq!(
            resolve_model(&command, &defaults),
            Some(ModelRef::new("anthropic", "claude-haiku"))
        );
        let bare = builtin_by_id("fix-grammar").unwrap();
        assert_eq!(
            resolve_model(&bare, &defaults),
            Some(ModelRef::new("openai", "gpt-4o"))
        );
        assert_eq!(resolve_model(&bare, &AiDefaults::default()), None);
    }
}
