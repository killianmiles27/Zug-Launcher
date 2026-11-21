//! Clean, Raycast-grade Quick AI tab with lightweight OpenIntelligentUI-inspired
//! structured response rendering (native GPUI, zero WebView).

use std::sync::{Arc, Mutex};

use gpui::{
    div, px, svg, ExternalPaths, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ai::structured::{parse_ui_blocks, CalloutKind, UiBlock};
use zug_ai::web_live::WebCitation;
use zug_ui::Tokens;

use crate::ai_settings::{provider_display_name, provider_logo_path};
use crate::desktop_shell::{QuickAiState, WebSearchMode};
use crate::icons::UiIcon;
use crate::ui_root::{caret, divider, kbd_chip, v_divider};
use crate::{glass, gpui_color, icons};

/// Renders the Quick AI tab inside the 750×474 launcher shell.
pub fn quick_ai_shell(
    shared: Arc<Mutex<QuickAiState>>,
    body_scroll: gpui::ScrollHandle,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;

    let (
        prompt,
        status,
        model_ref,
        connected,
        pending,
        streaming_prompt,
        streaming_text,
        streaming_had_image,
        turns,
        attachments,
        web_mode,
        picker_open,
        available_models,
        notice,
    ) = {
        let guard = shared.lock().expect("quick ai lock poisoned");
        let model_ref = guard.session.model().clone();
        let connected = model_ref.is_set();
        (
            guard.prompt.clone(),
            guard.status.clone(),
            model_ref,
            connected,
            guard.pending,
            guard.streaming_prompt.clone(),
            guard.streaming_text.clone(),
            guard.streaming_had_image,
            guard.turns.clone(),
            guard
                .attachments
                .iter()
                .map(|attachment| attachment.label().to_owned())
                .collect::<Vec<_>>(),
            guard.web_mode,
            guard.model_picker_open,
            guard.model_picker_open.then(|| guard.available_models()),
            guard.notice.clone(),
        )
    };

    // ── Auto-growing top input bar: wraps long prompts cleanly instead of clipping ──
    let (input_text, input_color) = if prompt.is_empty() {
        ("Ask AI...".to_owned(), tokens.color.text_tertiary)
    } else {
        (format!("{prompt}|"), tokens.color.text_primary)
    };
    let input_row = if prompt.is_empty() {
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(0.0))
            .child(caret())
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight(400.0))
                    .text_color(gpui_color(input_color))
                    .child(input_text),
            )
    } else {
        div()
            .flex_1()
            .min_w(px(0.0))
            .max_h(px(76.0))
            .overflow_hidden()
            .text_size(px(15.5))
            .font_weight(FontWeight(400.0))
            .text_color(gpui_color(input_color))
            .child(input_text)
    };

    let picker_shared = Arc::clone(&shared);
    let logo_path = if connected {
        provider_logo_path(&model_ref.provider)
    } else {
        "icons/sparkles.svg"
    };
    let short_model = if connected {
        model_ref
            .model
            .rsplit('/')
            .next()
            .unwrap_or(&model_ref.model)
            .to_owned()
    } else {
        "Select Model".to_owned()
    };
    let model_pill = div()
        .id("qai-model-pill")
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.0))
        .max_w(px(190.0))
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(gpui_color(if picker_open {
            tokens.color.accent_soft
        } else {
            tokens.color.kbd_bg
        }))
        .border(px(1.0))
        .border_color(gpui_color(if picker_open {
            tokens.color.accent
        } else {
            tokens.color.kbd_border
        }))
        .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
        .child(
            svg()
                .path(logo_path)
                .size(px(13.0))
                .text_color(gpui_color(if connected {
                    tokens.color.accent
                } else {
                    tokens.color.text_tertiary
                })),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child(short_model),
        )
        .on_click(move |_, window, _| {
            if let Ok(mut guard) = picker_shared.lock() {
                guard.toggle_model_picker();
            }
            window.refresh();
        });

    let back_chip = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(24.0))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.kbd_border))
        .child(icons::ui_icon(UiIcon::ArrowLeft, 14.0));

    let top_bar = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .min_h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .py(px(10.0))
        .child(back_chip)
        .child(input_row)
        .child(model_pill);

    // ── Attachment chips bar (only shown when files/screenshots attached) ──
    let attachment_strip = if attachments.is_empty() {
        None
    } else {
        let mut strip = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .px(px(20.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(gpui_color(tokens.color.divider));
        for (idx, label) in attachments.into_iter().enumerate() {
            let rm_shared = Arc::clone(&shared);
            strip = strip.child(
                div()
                    .id(gpui::SharedString::from(format!("qai-att-{idx}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(gpui_color(tokens.color.accent_soft))
                    .text_size(px(11.5))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .child(label)
                    .child(
                        div()
                            .text_color(gpui_color(tokens.color.text_secondary))
                            .child("\u{00D7}"),
                    )
                    .on_click(move |_, window, _| {
                        if let Ok(mut guard) = rm_shared.lock() {
                            guard.remove_attachment(idx);
                        }
                        window.refresh();
                    }),
            );
        }
        Some(strip)
    };

    // ── Clean editorial conversation body (Up/Down arrow scrollable) ──
    let mut body = div()
        .id("quick-ai-body")
        .track_scroll(&body_scroll)
        .flex()
        .flex_1()
        .flex_col()
        .gap(px(16.0))
        .px(px(20.0))
        .py(px(16.0))
        .overflow_y_scroll();

    if let Some(note) = notice {
        body = body.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(gpui_color(tokens.color.tag_bg))
                .text_size(px(12.0))
                .text_color(gpui_color(tokens.color.tag_text))
                .child(note),
        );
    }

    let is_error_status = !pending
        && !status.is_empty()
        && (status.contains("returned ")
            || status.contains("failed")
            || status.contains("No AI provider")
            || status.contains("No API key")
            || status.starts_with("Error"));

    if turns.is_empty() && !pending {
        if is_error_status {
            body = body.child(render_error_banner(&status));
        } else {
            body = body.child(render_empty_state(connected, &model_ref));
        }
    } else {
        for (t_idx, turn) in turns.iter().enumerate() {
            let mut turn_col = div().flex().flex_col().gap(px(8.0));

            // User prompt: quiet secondary label so the AI answer takes visual priority
            let mut user_line = div().flex().flex_row().items_center().gap(px(8.0)).child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(turn.user.clone()),
            );
            if turn.had_image {
                user_line = user_line.child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(gpui_color(tokens.color.tag_bg))
                        .text_size(px(10.5))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.tag_text))
                        .child("Screenshot"),
                );
            }
            turn_col = turn_col.child(user_line);

            // Assistant response: borderless airy flow with structured blocks
            let mut answer_col = div().flex().flex_col().gap(px(8.0));
            for (b_idx, block) in turn.blocks.iter().enumerate() {
                answer_col =
                    answer_col.child(render_ui_block(block, t_idx, b_idx, Arc::clone(&shared)));
            }
            if !turn.citations.is_empty() {
                answer_col = answer_col.child(render_citations(&turn.citations, t_idx));
            }
            turn_col = turn_col.child(answer_col);

            if t_idx + 1 < turns.len() {
                turn_col = turn_col.child(div().pt(px(4.0)).child(divider()));
            }
            body = body.child(turn_col);
        }

        if pending {
            let mut live_col = div().flex().flex_col().gap(px(8.0));
            if !turns.is_empty() {
                live_col = live_col.child(divider());
            }
            if !streaming_prompt.is_empty() {
                let mut u = div().flex().flex_row().items_center().gap(px(8.0)).child(
                    div()
                        .flex_1()
                        .text_size(px(13.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child(streaming_prompt),
                );
                if streaming_had_image {
                    u = u.child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(gpui_color(tokens.color.tag_bg))
                            .text_size(px(10.5))
                            .font_weight(FontWeight(500.0))
                            .text_color(gpui_color(tokens.color.tag_text))
                            .child("Screenshot"),
                    );
                }
                live_col = live_col.child(u);
            }
            if streaming_text.is_empty() {
                live_col = live_col.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .child(icons::ui_icon(UiIcon::Sparkles, 14.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .text_color(gpui_color(tokens.color.text_secondary))
                                .child(status),
                        ),
                );
            } else {
                let live_blocks = parse_ui_blocks(&streaming_text);
                for (b_idx, block) in live_blocks.iter().enumerate() {
                    live_col = live_col.child(render_ui_block(
                        block,
                        turns.len(),
                        b_idx,
                        Arc::clone(&shared),
                    ));
                }
            }
            body = body.child(live_col);
        } else if is_error_status {
            body = body.child(render_error_banner(&status));
        }
    }

    // ── Clean 40 px footer: Web toggle + subtle chat actions | Ask ↵ · Back Esc ──
    let web_shared = Arc::clone(&shared);
    let copy_shared = Arc::clone(&shared);
    let save_shared = Arc::clone(&shared);
    let new_shared = Arc::clone(&shared);
    let footer_bg: gpui::Hsla = gpui_color(tokens.glass.shadow_outer.color).into();
    let web_active = !matches!(web_mode, WebSearchMode::Off);
    let has_turns = !turns.is_empty();

    let mut left_footer = div().flex().flex_row().items_center().gap(px(6.0)).child(
        div()
            .id("qai-web-toggle")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(7.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .bg(gpui_color(if web_active {
                tokens.color.kbd_bg
            } else {
                tokens.color.row_hover
            }))
            .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
            .child(
                svg()
                    .path("icons/globe.svg")
                    .size(px(12.0))
                    .text_color(gpui_color(if web_active {
                        tokens.color.accent
                    } else {
                        tokens.color.text_tertiary
                    })),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(if web_active {
                        tokens.color.text_secondary
                    } else {
                        tokens.color.text_tertiary
                    }))
                    .child(web_mode.label()),
            )
            .on_click(move |_, window, _| {
                if let Ok(mut guard) = web_shared.lock() {
                    guard.cycle_web_mode();
                }
                window.refresh();
            }),
    );

    if has_turns {
        left_footer = left_footer
            .child(v_divider(12.0))
            .child(footer_mini_btn("qai-copy-chat", "Copy", move |window| {
                if let Ok(mut g) = copy_shared.lock() {
                    g.copy_transcript();
                }
                window.refresh();
            }))
            .child(footer_mini_btn("qai-save-md", "Save .md", move |window| {
                if let Ok(mut g) = save_shared.lock() {
                    g.save_transcript();
                }
                window.refresh();
            }))
            .child(footer_mini_btn("qai-new-chat", "New", move |window| {
                if let Ok(mut g) = new_shared.lock() {
                    g.reset_chat();
                }
                window.refresh();
            }));
    }

    let footer = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(footer_bg.opacity(0.22))
        .child(left_footer)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child("Ask"),
                )
                .child(kbd_chip("\u{21B5}"))
                .child(div().px(px(layout.spacing[0])).child(v_divider(14.0)))
                .child(
                    div()
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child("Back"),
                )
                .child(kbd_chip("Esc")),
        );

    // ── Drag-and-drop file/image support ──
    let drop_shared = Arc::clone(&shared);
    let mut shell = div()
        .id("quick-ai-shell")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .on_drop(move |paths: &ExternalPaths, window, _| {
            if let Ok(mut guard) = drop_shared.lock() {
                for path in paths.paths() {
                    guard.attach_file_path(path);
                }
            }
            window.refresh();
        })
        .child(top_bar)
        .child(divider());

    if let Some(strip) = attachment_strip {
        shell = shell.child(strip);
    }

    shell = shell.child(body).child(divider()).child(footer);

    // ── Floating model picker overlay ──
    if picker_open {
        let mut menu = div()
            .id("qai-model-dropdown")
            .absolute()
            .top(px(layout.search_bar_height + 6.0))
            .right(px(14.0))
            .w(px(270.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(6.0))
            .rounded(px(10.0))
            .bg(gpui_color(tokens.color.window_tint_compact))
            .border(px(1.0))
            .border_color(gpui_color(tokens.color.glass_border))
            .shadow(vec![glass::outer_shadow()]);

        let available_models = available_models.as_deref().unwrap_or_default();
        if available_models.is_empty() {
            menu = menu.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child("No models enabled yet. Open Settings (Ctrl+,) \u{2192} AI."),
            );
        } else {
            for (idx, model) in available_models.iter().enumerate() {
                let active = &model_ref == model;
                let pick_shared = Arc::clone(&shared);
                let selection = model.clone();
                menu = menu.child(
                    div()
                        .id(gpui::SharedString::from(format!("qai-pick-{idx}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(gpui_color(if active {
                            tokens.color.accent_soft
                        } else {
                            tokens.color.row_hover
                        }))
                        .child(
                            svg()
                                .path(provider_logo_path(&model.provider))
                                .size(px(14.0))
                                .text_color(gpui_color(tokens.color.accent)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight(if active { 600.0 } else { 500.0 }))
                                        .text_color(gpui_color(tokens.color.text_primary))
                                        .truncate()
                                        .child(model.model.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(gpui_color(tokens.color.text_tertiary))
                                        .truncate()
                                        .child(provider_display_name(&model.provider)),
                                ),
                        )
                        .on_click(move |_, window, _| {
                            if let Ok(mut guard) = pick_shared.lock() {
                                guard.select_model(selection.clone());
                                guard.model_picker_open = false;
                            }
                            window.refresh();
                        }),
                );
            }
        }
        shell = shell.child(menu);
    }

    shell
}

fn render_empty_state(connected: bool, model_ref: &zug_ai::ModelRef) -> impl IntoElement {
    let tokens = Tokens::get();
    let (title, subtitle) = if connected {
        (
            format!(
                "{} · {}",
                provider_display_name(&model_ref.provider),
                model_ref.model
            ),
            "Ask a quick question, paste or drop a file, or ask \"what's on my screen?\"",
        )
    } else {
        (
            "Connect an AI Provider".to_owned(),
            "Press Ctrl+, and open AI to sign in with ChatGPT, Ollama, OpenCode Go, OpenRouter, or an API key.",
        )
    };
    div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .py(px(56.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(36.0))
                .rounded(px(10.0))
                .bg(gpui_color(tokens.color.accent_soft))
                .child(
                    svg()
                        .path(if connected {
                            provider_logo_path(&model_ref.provider)
                        } else {
                            "icons/sparkles.svg"
                        })
                        .size(px(18.0))
                        .text_color(gpui_color(tokens.color.accent)),
                ),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(title),
        )
        .child(
            div()
                .max_w(px(460.0))
                .text_size(px(12.5))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .child(subtitle),
        )
}

fn render_error_banner(message: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let danger_bg: gpui::Hsla = gpui_color(tokens.color.danger).into();
    let friendly = if message.contains("error sending request") || message.contains("timed out") {
        "Couldn't reach the AI provider right now. Check your connection and press Enter to retry."
            .to_owned()
    } else if let Some((_, detail)) = message.split_once(": ") {
        detail.to_owned()
    } else {
        message.to_owned()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(8.0))
        .bg(danger_bg.opacity(0.12))
        .border_l_2()
        .border_color(gpui_color(tokens.color.danger))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(tokens.color.danger))
                .child("Couldn't complete request"),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(friendly),
        )
}

fn render_ui_block(
    block: &UiBlock,
    t_idx: usize,
    b_idx: usize,
    shared: Arc<Mutex<QuickAiState>>,
) -> impl IntoElement {
    let tokens = Tokens::get();
    match block {
        UiBlock::Heading { level, text } => div()
            .pt(px(2.0))
            .text_size(px(if *level <= 2 { 15.0 } else { 14.0 }))
            .font_weight(FontWeight(600.0))
            .text_color(gpui_color(tokens.color.text_primary))
            .child(text.clone())
            .into_any_element(),
        UiBlock::Paragraph(text) => div()
            .text_size(px(14.0))
            .text_color(gpui_color(tokens.color.text_primary))
            .child(text.clone())
            .into_any_element(),
        UiBlock::Callout { kind, text } => {
            let accent = match kind {
                CalloutKind::Info => tokens.color.accent,
                CalloutKind::Tip => tokens.color.success,
                CalloutKind::Warning => tokens.color.warning,
            };
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .bg(gpui_color(tokens.color.kbd_bg))
                .border_l_2()
                .border_color(gpui_color(accent))
                .text_size(px(12.5))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(text.clone())
                .into_any_element()
        }
        UiBlock::KeyValueCard { entries } => {
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(8.0))
                .bg(gpui_color(tokens.color.kbd_bg))
                .border(px(1.0))
                .border_color(gpui_color(tokens.color.divider));
            for (k, v) in entries {
                card = card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight(500.0))
                                .text_color(gpui_color(tokens.color.text_secondary))
                                .child(k.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight(600.0))
                                .text_color(gpui_color(tokens.color.text_primary))
                                .child(v.clone()),
                        ),
                );
            }
            card.into_any_element()
        }
        UiBlock::Code { language, code } => {
            let code_copy = code.clone();
            let lang_label = language.clone().unwrap_or_else(|| "code".to_owned());
            div()
                .flex()
                .flex_col()
                .rounded(px(8.0))
                .bg(gpui_color(tokens.color.window_tint_compact))
                .border(px(1.0))
                .border_color(gpui_color(tokens.color.divider))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(5.0))
                        .border_b_1()
                        .border_color(gpui_color(tokens.color.divider))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(gpui_color(tokens.color.text_tertiary))
                                .child(lang_label),
                        )
                        .child(
                            div()
                                .id(gpui::SharedString::from(format!(
                                    "qai-copy-{t_idx}-{b_idx}"
                                )))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(gpui_color(tokens.color.kbd_bg))
                                .text_size(px(10.5))
                                .text_color(gpui_color(tokens.color.text_secondary))
                                .child("Copy")
                                .on_click(move |_, window, _| {
                                    if let Ok(mut g) = shared.lock() {
                                        g.copy_text(&code_copy, "Copied code block.");
                                    }
                                    window.refresh();
                                }),
                        ),
                )
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(12.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(code.clone()),
                )
                .into_any_element()
        }
        UiBlock::Table { headers, rows } => {
            let mut tbl = div()
                .flex()
                .flex_col()
                .rounded(px(8.0))
                .border(px(1.0))
                .border_color(gpui_color(tokens.color.divider))
                .overflow_hidden();
            let mut hdr_row = div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .bg(gpui_color(tokens.color.kbd_bg))
                .border_b_1()
                .border_color(gpui_color(tokens.color.divider));
            for h in headers {
                hdr_row = hdr_row.child(
                    div()
                        .flex_1()
                        .text_size(px(11.5))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .truncate()
                        .child(h.clone()),
                );
            }
            tbl = tbl.child(hdr_row);
            for row in rows.iter().take(10) {
                let mut r = div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(gpui_color(tokens.color.divider));
                for cell in row {
                    r = r.child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(gpui_color(tokens.color.text_primary))
                            .truncate()
                            .child(cell.clone()),
                    );
                }
                tbl = tbl.child(r);
            }
            tbl.into_any_element()
        }
        UiBlock::List { ordered, items } => {
            let mut list = div().flex().flex_col().gap(px(4.0)).pl(px(4.0));
            for (i, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", i + 1)
                } else {
                    "\u{2022}".to_owned()
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(gpui_color(tokens.color.accent))
                                .child(marker),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(14.0))
                                .text_color(gpui_color(tokens.color.text_primary))
                                .child(item.clone()),
                        ),
                );
            }
            list.into_any_element()
        }
        UiBlock::Divider => divider().into_any_element(),
    }
}

fn render_citations(citations: &[WebCitation], t_idx: usize) -> impl IntoElement {
    let tokens = Tokens::get();
    let mut row = div().flex().flex_row().flex_wrap().gap(px(6.0)).pt(px(4.0));
    for (c_idx, cite) in citations.iter().take(4).enumerate() {
        let url = cite.url.clone();
        row = row.child(
            div()
                .id(gpui::SharedString::from(format!(
                    "qai-cite-{t_idx}-{c_idx}"
                )))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(gpui_color(tokens.color.tag_bg))
                .text_size(px(11.0))
                .text_color(gpui_color(tokens.color.tag_text))
                .child(format!("[{}] {}", c_idx + 1, cite.title))
                .on_click(move |_, _, _| {
                    if !zug_platform::dry_run_enabled() {
                        #[cfg(windows)]
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &url])
                            .spawn();
                    }
                }),
        );
    }
    row
}

fn footer_mini_btn(
    id: &'static str,
    label: &'static str,
    on_press: impl Fn(&mut gpui::Window) + 'static,
) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .id(id)
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
        .text_size(px(11.5))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(tokens.color.text_secondary))
        .child(label)
        .on_click(move |_, window, _| on_press(window))
}
