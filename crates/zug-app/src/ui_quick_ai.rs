//! Quick AI — the editorial conversation panel in the **Birch Paper** /
//! **Moonlit Pine** design language (native GPUI, zero WebView).
//!
//! Every colour is read from [`zug_ui::active_palette`] and every size from
//! [`Tokens::get`], so a theme switch repaints the panel without a single hex
//! literal in this file. The panel is four bands: a header rail (back, Saturn
//! mark, title, model pill), a scrolling transcript, a compact composer with a
//! real `accent_focus` caret, and a footer rail with monospaced keycaps.

use std::sync::{Arc, Mutex};

use gpui::{
    div, px, svg, ExternalPaths, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ai::structured::{parse_ui_blocks, CalloutKind, UiBlock};
use zug_ai::web_live::WebCitation;
use zug_ui::{active_palette, Tokens};

use crate::ai_settings::{provider_display_name, provider_logo_path};
use crate::desktop_shell::{QuickAiState, WebSearchMode};
use crate::gpui_color;

/// Renders the Quick AI tab inside the 750×474 launcher shell.
pub fn quick_ai_shell(
    shared: Arc<Mutex<QuickAiState>>,
    body_scroll: gpui::ScrollHandle,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    let layout = &tokens.layout;
    let radii = &tokens.radii;
    let fonts = &tokens.type_;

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

    // ── Header rail: ← Back · Saturn mark + Quick AI · presence · model pill ──
    let back_shared = Arc::clone(&shared);
    let back_button = div()
        .id("qai-back")
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(28.0))
        .rounded(px(radii.control))
        .bg(gpui_color(palette.card))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .hover(|state| state.bg(gpui_color(palette.surface)))
        .child(
            svg()
                .path("icons/arrow-left.svg")
                .size(px(14.0))
                .text_color(gpui_color(palette.ink)),
        )
        .on_click(move |_, window, _| {
            if let Ok(mut guard) = back_shared.lock() {
                guard.exit();
            }
            window.refresh();
        });

    let title = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0()
        .child(
            svg()
                .path("zug-glyph.svg")
                .size(px(16.0))
                .text_color(gpui_color(palette.accent)),
        )
        .child(
            div()
                .font_family(fonts.family_serif.clone())
                .text_size(px(16.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child("Quick AI"),
        );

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
        .gap(px(4.0))
        .max_w(px(200.0))
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(radii.control))
        .bg(gpui_color(if picker_open {
            palette.accent_soft
        } else {
            palette.card
        }))
        .border(px(1.0))
        .border_color(gpui_color(if picker_open {
            palette.accent
        } else {
            palette.border
        }))
        .hover(|state| state.bg(gpui_color(palette.surface)))
        .child(
            svg()
                .path(logo_path)
                .size(px(14.0))
                .text_color(gpui_color(if connected {
                    palette.accent
                } else {
                    palette.muted
                })),
        )
        .child(
            div()
                .font_family(fonts.family.clone())
                .text_size(px(12.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(short_model),
        )
        .on_click(move |_, window, _| {
            if let Ok(mut guard) = picker_shared.lock() {
                guard.toggle_model_picker();
            }
            window.refresh();
        });

    let mut trailing = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    if pending {
        // Copper / lantern-amber presence: the one warm accent on the page.
        trailing = trailing.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .h(px(24.0))
                .child(
                    div()
                        .size(px(6.0))
                        .rounded(px(radii.pill))
                        .bg(gpui_color(palette.presence)),
                )
                .child(
                    div()
                        .font_family(fonts.family_mono.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
                        .child(if streaming_text.is_empty() {
                            "Thinking"
                        } else {
                            "Writing"
                        }),
                ),
        );
    }
    // Conversation history badge: what the footer's Copy / Save `.md`
    // buttons would persist right now (`QuickAiState::turns`). It is the
    // visible half of the transcript persistence hook — the footer buttons
    // are the action half ([`QuickAiState::copy_transcript`],
    // [`QuickAiState::save_transcript`]).
    if !turns.is_empty() {
        trailing = trailing.child(turn_badge(turns.len()));
    }
    trailing = trailing.child(model_pill);

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[4]))
        .bg(gpui_color(palette.rail))
        .child(back_button)
        .child(title)
        .child(div().flex_1())
        .child(trailing);

    // ── Attachment chips (only when files or screenshots are attached) ──
    let attachment_strip = if attachments.is_empty() {
        None
    } else {
        let mut strip = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .px(px(layout.spacing[4]))
            .py(px(8.0));
        for (idx, label) in attachments.into_iter().enumerate() {
            let remove_shared = Arc::clone(&shared);
            strip = strip.child(
                div()
                    .id(gpui::SharedString::from(format!("qai-att-{idx}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(radii.control))
                    .bg(gpui_color(palette.surface))
                    .border(px(1.0))
                    .border_color(gpui_color(palette.border))
                    .hover(|state| state.border_color(gpui_color(palette.accent)))
                    .font_family(fonts.family_mono.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.ink))
                    .child(label)
                    .child(
                        div()
                            .text_color(gpui_color(palette.muted))
                            .child("\u{00D7}"),
                    )
                    .on_click(move |_, window, _| {
                        if let Ok(mut guard) = remove_shared.lock() {
                            guard.remove_attachment(idx);
                        }
                        window.refresh();
                    }),
            );
        }
        Some(strip)
    };

    // ── Scrolling transcript ──
    let mut body = div()
        .id("quick-ai-body")
        .track_scroll(&body_scroll)
        .flex()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .gap(px(16.0))
        .px(px(layout.spacing[4]))
        .py(px(layout.spacing[3]))
        .overflow_y_scroll();

    if let Some(note) = notice {
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(radii.control))
                .bg(gpui_color(palette.surface))
                .border(px(1.0))
                .border_color(gpui_color(palette.border))
                .child(
                    div()
                        .font_family(fonts.family_mono.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.accent))
                        .child("Note"),
                )
                .child(
                    div()
                        .flex_1()
                        .font_family(fonts.family.clone())
                        .text_size(px(12.0))
                        .text_color(gpui_color(palette.ink))
                        .child(note),
                ),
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
            body = body.child(render_empty_state(
                connected,
                &model_ref,
                Arc::clone(&shared),
            ));
        }
    } else {
        for (t_idx, turn) in turns.iter().enumerate() {
            let mut turn_col = div().flex().flex_col().gap(px(12.0));
            turn_col = turn_col.child(user_prompt_card(&turn.user, turn.had_image));

            let mut answer_col = div().flex().flex_col().gap(px(10.0));
            for (b_idx, block) in turn.blocks.iter().enumerate() {
                answer_col =
                    answer_col.child(render_ui_block(block, t_idx, b_idx, Arc::clone(&shared)));
            }
            if !turn.citations.is_empty() {
                answer_col = answer_col.child(render_citations(&turn.citations, t_idx));
            }
            turn_col = turn_col.child(answer_col);

            if t_idx + 1 < turns.len() {
                turn_col = turn_col.child(div().pt(px(4.0)).child(hairline()));
            }
            body = body.child(turn_col);
        }

        if pending {
            let mut live_col = div().flex().flex_col().gap(px(12.0));
            if !turns.is_empty() {
                live_col = live_col.child(hairline());
            }
            if !streaming_prompt.is_empty() {
                live_col = live_col.child(user_prompt_card(&streaming_prompt, streaming_had_image));
            }
            if streaming_text.is_empty() {
                live_col = live_col.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .size(px(6.0))
                                .rounded(px(radii.pill))
                                .bg(gpui_color(palette.presence)),
                        )
                        .child(
                            div()
                                .font_family(fonts.family.clone())
                                .text_size(px(12.5))
                                .text_color(gpui_color(palette.muted))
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

    // ── Composer: clean 1 px rim, real accent caret, no fake `|` ──
    let composer_text = composer_line(&prompt);
    let composer_content = if prompt.is_empty() {
        div()
            .flex_1()
            .min_w(px(0.0))
            .font_family(fonts.family.clone())
            .text_size(px(15.0))
            .font_weight(FontWeight(400.0))
            .line_height(px(22.0))
            .text_color(gpui_color(palette.muted))
            .child("Ask anything\u{2026}")
    } else {
        div()
            .flex_1()
            .min_w(px(0.0))
            .max_h(px(72.0))
            .overflow_hidden()
            .font_family(fonts.family.clone())
            .text_size(px(15.0))
            .font_weight(FontWeight(500.0))
            .line_height(px(22.0))
            .text_color(gpui_color(palette.ink))
            .child(composer_text.to_owned())
    };

    let composer = div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .min_h(px(40.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(radii.card))
        .bg(gpui_color(palette.card))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .child(accent_caret())
        .child(composer_content);

    let composer_band = div()
        .px(px(layout.spacing[4]))
        .pb(px(layout.spacing[2]))
        .child(composer);

    // ── Footer rail: Web toggle · transcript actions | Ask ↵ · Back Esc ──
    let web_shared = Arc::clone(&shared);
    let copy_shared = Arc::clone(&shared);
    let save_shared = Arc::clone(&shared);
    let new_shared = Arc::clone(&shared);
    let web_active = !matches!(web_mode, WebSearchMode::Off);
    let has_turns = !turns.is_empty();

    let web_toggle = div()
        .id("qai-web-toggle")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(radii.control))
        .bg(gpui_color(palette.card))
        .border(px(1.0))
        .border_color(gpui_color(if web_active {
            palette.accent_border
        } else {
            palette.border
        }))
        .hover(|state| state.bg(gpui_color(palette.surface)))
        .child(
            svg()
                .path("icons/globe.svg")
                .size(px(12.0))
                .text_color(gpui_color(if web_active {
                    palette.accent
                } else {
                    palette.muted
                })),
        )
        .child(
            div()
                .font_family(fonts.family.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(if web_active {
                    palette.accent
                } else {
                    palette.muted
                }))
                .child(web_mode.label()),
        )
        .on_click(move |_, window, _| {
            if let Ok(mut guard) = web_shared.lock() {
                guard.cycle_web_mode();
            }
            window.refresh();
        });

    let mut left_footer = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(web_toggle);
    if has_turns {
        left_footer = left_footer
            .child(v_hairline(16.0))
            .child(footer_mini_btn("qai-copy-chat", "Copy", move |window| {
                if let Ok(mut guard) = copy_shared.lock() {
                    guard.copy_transcript();
                }
                window.refresh();
            }))
            .child(footer_mini_btn("qai-save-md", "Save .md", move |window| {
                if let Ok(mut guard) = save_shared.lock() {
                    guard.save_transcript();
                }
                window.refresh();
            }))
            .child(footer_mini_btn("qai-new-chat", "New", move |window| {
                if let Ok(mut guard) = new_shared.lock() {
                    guard.reset_chat();
                }
                window.refresh();
            }));
    }

    let footer = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[4]))
        .bg(gpui_color(palette.rail))
        .child(left_footer)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(fonts.family.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child("Ask"),
                )
                .child(mono_keycap("\u{21B5}"))
                .child(v_hairline(16.0))
                .child(
                    div()
                        .font_family(fonts.family.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.ink))
                        .child("Back"),
                )
                .child(mono_keycap("Esc")),
        );

    // ── Drag-and-drop file/image support ──
    let drop_shared = Arc::clone(&shared);
    let mut shell = div()
        .id("quick-ai-shell")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .font_family(fonts.family.clone())
        .text_color(gpui_color(palette.ink))
        .bg(gpui_color(palette.bg))
        .child(header)
        .child(hairline())
        .on_drop(move |paths: &ExternalPaths, window, _| {
            if let Ok(mut guard) = drop_shared.lock() {
                for path in paths.paths() {
                    guard.attach_file_path(path);
                }
            }
            window.refresh();
        });

    if let Some(strip) = attachment_strip {
        shell = shell.child(strip);
    }

    shell = shell
        .child(body)
        .child(composer_band)
        .child(hairline())
        .child(footer);

    // ── Floating model picker overlay ──
    if picker_open {
        let mut menu = div()
            .id("qai-model-dropdown")
            .absolute()
            .top(px(layout.search_bar_height + 8.0))
            .right(px(layout.spacing[4]))
            .w(px(270.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(8.0))
            .rounded(px(radii.modal))
            .bg(gpui_color(palette.card))
            .border(px(1.0))
            .border_color(gpui_color(palette.border));

        let available_models = available_models.as_deref().unwrap_or_default();
        if available_models.is_empty() {
            menu = menu.child(
                div()
                    .px(px(8.0))
                    .py(px(8.0))
                    .font_family(fonts.family.clone())
                    .text_size(px(12.0))
                    .text_color(gpui_color(palette.muted))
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
                        .min_h(px(40.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(radii.control))
                        .bg(gpui_color(if active {
                            palette.accent_soft
                        } else {
                            palette.card
                        }))
                        .border(px(1.0))
                        .border_color(gpui_color(if active {
                            palette.accent_border
                        } else {
                            palette.card
                        }))
                        .hover(|state| state.bg(gpui_color(palette.surface)))
                        .child(
                            svg()
                                .path(provider_logo_path(&model.provider))
                                .size(px(14.0))
                                .text_color(gpui_color(palette.accent)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .font_family(fonts.family.clone())
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight(if active { 600.0 } else { 500.0 }))
                                        .text_color(gpui_color(palette.ink))
                                        .truncate()
                                        .child(model.model.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(fonts.family_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(gpui_color(palette.muted))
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

/// A user prompt as a crisp paper card (Archivo, `card` fill, 1 px rim).
fn user_prompt_card(text: &str, had_image: bool) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let radii = &tokens.radii;
    let fonts = &tokens.type_;

    let mut card = div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(radii.card))
        .bg(gpui_color(palette.card))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .child(
            div()
                .mt(px(2.0))
                .flex_shrink_0()
                .font_family(fonts.family_mono.clone())
                .text_size(px(10.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.muted))
                .child("You"),
        )
        .child(
            div()
                .flex_1()
                .font_family(fonts.family.clone())
                .text_size(px(14.0))
                .font_weight(FontWeight(500.0))
                .line_height(px(20.0))
                .text_color(gpui_color(palette.ink))
                .child(text.to_owned()),
        );
    if had_image {
        card = card.child(
            div()
                .flex_shrink_0()
                .h(px(20.0))
                .px(px(8.0))
                .rounded(px(radii.pill))
                .bg(gpui_color(palette.surface))
                .border(px(1.0))
                .border_color(gpui_color(palette.border))
                .font_family(fonts.family_mono.clone())
                .text_size(px(10.0))
                .text_color(gpui_color(palette.muted))
                .child("Screenshot"),
        );
    }
    card
}

fn render_empty_state(
    connected: bool,
    model_ref: &zug_ai::ModelRef,
    shared: Arc<Mutex<QuickAiState>>,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let radii = &tokens.radii;
    let fonts = &tokens.type_;

    let mut column = div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .py(px(tokens.layout.spacing[4]));

    column = column.child(
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(48.0))
            .rounded(px(radii.pill))
            .bg(gpui_color(palette.surface))
            .border(px(1.0))
            .border_color(gpui_color(palette.border))
            .child(
                svg()
                    .path("zug-glyph.svg")
                    .size(px(24.0))
                    .text_color(gpui_color(palette.accent)),
            ),
    );

    if connected {
        column = column
            .child(
                div()
                    .font_family(fonts.family_serif.clone())
                    .text_size(px(20.0))
                    .font_weight(FontWeight(600.0))
                    .line_height(px(26.0))
                    .text_center()
                    .text_color(gpui_color(palette.ink))
                    .child("Ask a quick question"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .font_family(fonts.family.clone())
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_center()
                    .text_color(gpui_color(palette.muted))
                    .child(format!(
                        "{} \u{00B7} {}. Paste or drop a file, or ask what is on your screen.",
                        provider_display_name(&model_ref.provider),
                        model_ref.model
                    )),
            );

        let mut suggestions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(8.0))
            .pt(px(4.0));
        for (idx, suggestion) in [
            "What's on my screen?",
            "Summarize this error",
            "Explain this code",
        ]
        .into_iter()
        .enumerate()
        {
            let chip_shared = Arc::clone(&shared);
            suggestions = suggestions.child(
                div()
                    .id(gpui::SharedString::from(format!("qai-suggest-{idx}")))
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(px(12.0))
                    .rounded(px(radii.control))
                    .bg(gpui_color(palette.card))
                    .border(px(1.0))
                    .border_color(gpui_color(palette.border))
                    .hover(|state| {
                        state
                            .bg(gpui_color(palette.surface))
                            .border_color(gpui_color(palette.accent))
                    })
                    .font_family(fonts.family.clone())
                    .text_size(px(12.0))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.ink))
                    .child(suggestion)
                    .on_click(move |_, window, _| {
                        if let Ok(mut guard) = chip_shared.lock() {
                            guard.prompt = suggestion.to_owned();
                        }
                        window.refresh();
                    }),
            );
        }
        column = column.child(suggestions);
    } else {
        column = column
            .child(
                div()
                    .font_family(fonts.family_serif.clone())
                    .text_size(px(20.0))
                    .font_weight(FontWeight(600.0))
                    .line_height(px(26.0))
                    .text_center()
                    .text_color(gpui_color(palette.ink))
                    .child("Connect an AI provider"),
            )
            .child(
                div()
                    .max_w(px(400.0))
                    .font_family(fonts.family.clone())
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_center()
                    .text_color(gpui_color(palette.muted))
                    .child(
                        "Zug runs on your own keys. Add one, or sign in once, and this panel starts answering.",
                    ),
            );

        // NOTE(shell): the Settings route lives in `lib.rs` and is not
        // reachable from the Quick AI state handle. This primary action closes
        // Quick AI back to the launcher, where `Ctrl+,` opens Settings — the
        // shell owner can swap `exit` for `open_settings_route` when it wires
        // the hand-off through.
        let settings_shared = Arc::clone(&shared);
        column = column.child(
            div()
                .id("qai-open-settings")
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .h(px(32.0))
                .px(px(16.0))
                .rounded(px(radii.control))
                .bg(gpui_color(palette.accent_btn))
                .hover(|state| state.bg(gpui_color(palette.accent_hover)))
                .font_family(fonts.family.clone())
                .text_size(px(14.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.accent_ink))
                .child("Open AI Settings")
                .child(
                    div()
                        .font_family(fonts.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(500.0))
                        .child("Ctrl+,"),
                )
                .on_click(move |_, window, _| {
                    if let Ok(mut guard) = settings_shared.lock() {
                        guard.exit();
                    }
                    window.refresh();
                }),
        );
    }

    column
}

fn render_error_banner(message: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let radii = &tokens.radii;
    let fonts = &tokens.type_;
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
        .gap(px(4.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(radii.control))
        .bg(gpui_color(palette.surface))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .child(
            div()
                .font_family(fonts.family_mono.clone())
                .text_size(px(10.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.danger))
                .child("Error"),
        )
        .child(
            div()
                .font_family(fonts.family.clone())
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(gpui_color(palette.ink))
                .child(friendly),
        )
}

fn render_ui_block(
    block: &UiBlock,
    t_idx: usize,
    b_idx: usize,
    shared: Arc<Mutex<QuickAiState>>,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let radii = &tokens.radii;
    let fonts = &tokens.type_;

    match block {
        UiBlock::Heading { level, text } => div()
            .pt(px(4.0))
            .font_family(fonts.family_serif.clone())
            .text_size(px(if *level <= 2 { 16.0 } else { 14.0 }))
            .font_weight(FontWeight(600.0))
            .line_height(px(22.0))
            .text_color(gpui_color(palette.ink))
            .child(text.clone())
            .into_any_element(),
        UiBlock::Paragraph(text) => div()
            .font_family(fonts.family_serif.clone())
            .text_size(px(14.0))
            .line_height(px(23.0))
            .text_color(gpui_color(palette.ink))
            .child(text.clone())
            .into_any_element(),
        UiBlock::Callout { kind, text } => {
            let (accent, label) = match kind {
                CalloutKind::Info => (palette.accent, "Note"),
                CalloutKind::Tip => (palette.success, "Tip"),
                CalloutKind::Warning => (palette.warning, "Warning"),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(radii.control))
                .bg(gpui_color(palette.surface))
                .border(px(1.0))
                .border_color(gpui_color(palette.border))
                .child(
                    // The dot carries the semantic colour; the label stays ink
                    // so every callout kind clears the 4.5:1 text floor.
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .size(px(6.0))
                                .rounded(px(radii.pill))
                                .bg(gpui_color(accent)),
                        )
                        .child(
                            div()
                                .font_family(fonts.family_mono.clone())
                                .text_size(px(10.0))
                                .font_weight(FontWeight(500.0))
                                .text_color(gpui_color(palette.ink))
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .font_family(fonts.family_serif.clone())
                        .text_size(px(14.0))
                        .line_height(px(21.0))
                        .text_color(gpui_color(palette.ink))
                        .child(text.clone()),
                )
                .into_any_element()
        }
        UiBlock::KeyValueCard { entries } => {
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(radii.card))
                .bg(gpui_color(palette.surface))
                .border(px(1.0))
                .border_color(gpui_color(palette.border));
            for (key, value) in entries {
                card = card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .font_family(fonts.family.clone())
                                .text_size(px(12.0))
                                .text_color(gpui_color(palette.muted))
                                .child(key.clone()),
                        )
                        .child(
                            div()
                                .font_family(fonts.family_mono.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight(500.0))
                                .text_color(gpui_color(palette.ink))
                                .child(value.clone()),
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
                .rounded(px(radii.control))
                .bg(gpui_color(palette.surface))
                .border(px(1.0))
                .border_color(gpui_color(palette.border))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(4.0))
                        .border_b_1()
                        .border_color(gpui_color(palette.border))
                        .child(
                            div()
                                .font_family(fonts.family_mono.clone())
                                .text_size(px(10.0))
                                .text_color(gpui_color(palette.muted))
                                .child(lang_label),
                        )
                        .child(
                            div()
                                .id(gpui::SharedString::from(format!(
                                    "qai-copy-{t_idx}-{b_idx}"
                                )))
                                .flex()
                                .items_center()
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(radii.control))
                                .hover(|state| state.bg(gpui_color(palette.card)))
                                .font_family(fonts.family_mono.clone())
                                .text_size(px(10.0))
                                .text_color(gpui_color(palette.muted))
                                .child("Copy")
                                .on_click(move |_, window, _| {
                                    if let Ok(mut guard) = shared.lock() {
                                        guard.copy_text(&code_copy, "Copied code block.");
                                    }
                                    window.refresh();
                                }),
                        ),
                )
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .font_family(fonts.family_mono.clone())
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(gpui_color(palette.ink))
                        .child(code.clone()),
                )
                .into_any_element()
        }
        UiBlock::Table { headers, rows } => {
            let mut table = div()
                .flex()
                .flex_col()
                .rounded(px(radii.control))
                .bg(gpui_color(palette.card))
                .border(px(1.0))
                .border_color(gpui_color(palette.border))
                .overflow_hidden();
            let mut header_row = div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .bg(gpui_color(palette.surface))
                .border_b_1()
                .border_color(gpui_color(palette.border));
            for header in headers {
                header_row = header_row.child(
                    div()
                        .flex_1()
                        .font_family(fonts.family_mono.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
                        .truncate()
                        .child(header.clone()),
                );
            }
            table = table.child(header_row);
            for row in rows.iter().take(10) {
                let mut table_row = div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(gpui_color(palette.divider));
                for cell in row {
                    table_row = table_row.child(
                        div()
                            .flex_1()
                            .font_family(fonts.family.clone())
                            .text_size(px(12.0))
                            .text_color(gpui_color(palette.ink))
                            .truncate()
                            .child(cell.clone()),
                    );
                }
                table = table.child(table_row);
            }
            table.into_any_element()
        }
        UiBlock::List { ordered, items } => {
            let mut list = div().flex().flex_col().gap(px(4.0)).pl(px(4.0));
            for (index, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", index + 1)
                } else {
                    "\u{2022}".to_owned()
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(fonts.family_mono.clone())
                                .text_size(px(12.0))
                                .line_height(px(23.0))
                                .text_color(gpui_color(palette.accent))
                                .child(marker),
                        )
                        .child(
                            div()
                                .flex_1()
                                .font_family(fonts.family_serif.clone())
                                .text_size(px(14.0))
                                .line_height(px(23.0))
                                .text_color(gpui_color(palette.ink))
                                .child(item.clone()),
                        ),
                );
            }
            list.into_any_element()
        }
        UiBlock::Divider => hairline().into_any_element(),
    }
}

/// Safe, clickable citation pills.
///
/// A URL that is not a plain `http(s)` URL (or that carries shell
/// metacharacters) still renders, so the title is visible, but it never
/// becomes clickable — see [`safe_citation_url`].
fn render_citations(citations: &[WebCitation], t_idx: usize) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let radii = &tokens.radii;
    let fonts = &tokens.type_;

    let mut row = div().flex().flex_row().flex_wrap().gap(px(8.0)).pt(px(4.0));
    for (c_idx, cite) in citations.iter().take(4).enumerate() {
        let safe_url = safe_citation_url(&cite.url).map(str::to_owned);
        let clickable = safe_url.is_some();
        let mut pill = div()
            .id(gpui::SharedString::from(format!(
                "qai-cite-{t_idx}-{c_idx}"
            )))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .max_w(px(280.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(radii.pill))
            .bg(gpui_color(if clickable {
                palette.card
            } else {
                palette.surface
            }))
            .border(px(1.0))
            .border_color(gpui_color(palette.border))
            .child(
                div()
                    .font_family(fonts.family_mono.clone())
                    .text_size(px(10.0))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(if clickable {
                        palette.accent
                    } else {
                        palette.muted
                    }))
                    .child(format!("[{}]", c_idx + 1)),
            )
            .child(
                div()
                    .truncate()
                    .font_family(fonts.family.clone())
                    .text_size(px(11.5))
                    .text_color(gpui_color(if clickable {
                        palette.ink
                    } else {
                        palette.muted
                    }))
                    .child(cite.title.clone()),
            );

        if let Some(url) = safe_url {
            pill = pill
                .hover(|state| {
                    state
                        .bg(gpui_color(palette.surface))
                        .border_color(gpui_color(palette.accent))
                })
                .on_click(move |_, _, _| {
                    // Direct `ShellExecuteW` launch of a validated URL — never
                    // `cmd.exe`, so `&`, `|` and friends cannot become commands.
                    let _ = open_citation(&url);
                });
        }
        row = row.child(pill);
    }
    row
}

/// Text of the conversation-history badge (`1 turn`, `4 turns`).
///
/// Pure so the wording is unit-testable and the count can never render as
/// an empty chip. `0` has no badge at all — [`turn_badge`] is only called
/// with a non-empty transcript.
pub fn turn_badge_label(count: usize) -> String {
    format!(
        "{count} {}",
        if count == 1 { "turn" } else { "turns" }
    )
}

/// `N turns` badge in the header rail: the size of the conversation the
/// footer's Copy / Save `.md` buttons persist.
///
/// Every colour and size comes from [`active_palette`] / [`Tokens::get`],
/// like the rest of the panel, so the badge follows a theme switch with no
/// extra wiring. Muted on purpose: it informs, it never competes with the
/// model pill.
fn turn_badge(count: usize) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.surface))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(10.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.muted))
        .child(turn_badge_label(count))
}

fn footer_mini_btn(
    id: &'static str,
    label: &'static str,
    on_press: impl Fn(&mut gpui::Window) + 'static,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(tokens.radii.control))
        .hover(|state| state.bg(gpui_color(palette.surface)))
        .font_family(tokens.type_.family.clone())
        .text_size(px(11.5))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.ink))
        .child(label)
        .on_click(move |_, window, _| on_press(window))
}

/// 1 px horizontal rule in the active palette.
fn hairline() -> impl IntoElement {
    div().h(px(1.0)).bg(gpui_color(active_palette().divider))
}

/// 1 px vertical rule of `height_px` in the active palette.
fn v_hairline(height_px: f32) -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(height_px))
        .bg(gpui_color(active_palette().divider))
}

/// A real caret: 1.5 px `accent_focus` bar, never an ASCII `|` in the text.
fn accent_caret() -> impl IntoElement {
    div()
        .mt(px(1.0))
        .flex_shrink_0()
        .w(px(1.5))
        .h(px(20.0))
        .rounded(px(1.0))
        .bg(gpui_color(active_palette().accent_focus))
}

/// JetBrains Mono keycap, 24 px tall so it doubles as an honest hit target.
fn mono_keycap(label: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let is_symbol = label.chars().count() == 1;
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(24.0))
        .min_w(px(24.0))
        .px(px(if is_symbol { 4.0 } else { 8.0 }))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.kbd_bg))
        .border(px(1.0))
        .border_color(gpui_color(palette.kbd_border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(if is_symbol { 12.0 } else { 11.5 }))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.ink))
        .child(label.to_owned())
}

/// The composer's visible text: the prompt verbatim.
///
/// The caret is painted as a separate `accent_focus` bar, so the typed string
/// never grows a fake trailing `|` (which used to be copied and sent as part
/// of the question).
fn composer_line(prompt: &str) -> &str {
    prompt
}

/// Rejects anything that is not a plain `http(s)` URL a browser can open
/// directly, and refuses shell metacharacters on the way.
///
/// The citation click path used to be `cmd /C start <url>`, so a citation such
/// as `https://x.com&calc` or `javascript:…` turned into a command. Launches
/// now go straight to `ShellExecuteW` through [`zug_links::launch_url`]; this
/// check is the belt to that braces. Whitespace and control characters are
/// refused outright, `&` is only tolerated inside a query string (where it is
/// data, not a command separator), and backslashes/quotes/redirection symbols
/// never pass.
fn safe_citation_url(url: &str) -> Option<&str> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let has_http_scheme = url
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("http://"));
    let has_https_scheme = url
        .get(..8)
        .is_some_and(|head| head.eq_ignore_ascii_case("https://"));
    if !has_http_scheme && !has_https_scheme {
        return None;
    }
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return None;
    }
    let query_start = url.find(['?', '#']);
    for (index, character) in url.char_indices() {
        let in_query = query_start.is_some_and(|start| index > start);
        let allowed = match character {
            '\\' | '"' | '\'' | '`' | '|' | '<' | '>' | '^' => false,
            // `&` separates commands in a shell and joins parameters in a
            // query string; only the latter is safe to keep.
            '&' => in_query,
            other => !other.is_control(),
        };
        if !allowed {
            return None;
        }
    }
    Some(url)
}

/// Launches a citation through the injected runner (the test seam) or
/// [`zug_links::PlatformRunner`] in the app.
fn open_citation_with(
    runner: &dyn zug_links::CommandRunner,
    url: &str,
) -> Result<zug_links::LaunchOutcome, zug_links::LinksError> {
    match safe_citation_url(url) {
        Some(url) => zug_links::launch_url(runner, url, &zug_links::LaunchTarget::SystemUrl),
        None => Err(zug_links::LinksError::InvalidUrl(format!(
            "refused unsafe citation URL {url:?}"
        ))),
    }
}

fn open_citation(url: &str) -> Result<zug_links::LaunchOutcome, zug_links::LinksError> {
    open_citation_with(&zug_links::PlatformRunner, url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_urls_reject_shell_metacharacters_and_foreign_schemes() {
        for url in [
            "javascript:alert(1)",
            "javascript:require('child_process').exec('calc')",
            "ile:///C:/Windows/System32/calc.exe",
            "file:///C:/Windows/System32/calc.exe",
            "cmd.exe /C calc",
            "https://x.com&calc",
            "https://x.com/\" & calc",
            "https://x.com/a b",
            "https://x.com/a\tb",
            "https://x.com/a\nb",
            "https://x.com\\calc",
            "https://x.com|calc",
            "https://x.com/^calc",
            "https://x.com?a=1&b=2|calc",
            "",
            "   ",
        ] {
            assert!(
                safe_citation_url(url).is_none(),
                "{url:?} must be refused, not launched"
            );
        }

        // Query strings keep their `&`: it is data there, not a separator.
        assert_eq!(
            safe_citation_url(" https://example.com/story?a=1&b=2 "),
            Some("https://example.com/story?a=1&b=2")
        );
        assert_eq!(
            safe_citation_url("HTTPS://example.com/Path#frag"),
            Some("HTTPS://example.com/Path#frag")
        );
    }

    #[test]
    fn citation_launch_is_direct_and_never_through_a_shell() {
        let runner = zug_links::FakeRunner::new();
        for url in [
            "javascript:alert(1)",
            "ile:///C:/Windows/System32/calc.exe",
            "https://x.com&calc",
        ] {
            assert!(
                open_citation_with(&runner, url).is_err(),
                "{url:?} must not launch"
            );
        }
        assert!(
            runner.calls().is_empty(),
            "refused citations must never reach a runner: {:?}",
            runner.calls()
        );

        open_citation_with(&runner, "https://example.com/story?a=1&b=2")
            .expect("a validated citation launches");
        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].file, "https://example.com/story?a=1&b=2");
        assert!(
            calls[0].parameters.is_empty(),
            "the URL is the target, not an argument: {:?}",
            calls[0]
        );
        let command_line = format!("{} {}", calls[0].file, calls[0].parameters).to_lowercase();
        assert!(
            !command_line.contains("cmd") && !command_line.contains(" /c "),
            "direct ShellExecute launch, no shell: {command_line}"
        );
    }

    #[test]
    fn turn_badge_counts_read_as_words() {
        assert_eq!(turn_badge_label(1), "1 turn");
        assert_eq!(turn_badge_label(2), "2 turns");
        assert_eq!(turn_badge_label(17), "17 turns");
    }

    #[test]
    fn composer_text_is_the_prompt_verbatim_without_a_fake_caret() {
        let prompt = "summarize this error";
        assert_eq!(composer_line(prompt), prompt);
        assert!(
            !composer_line(prompt).contains('|'),
            "the ASCII caret hack must stay gone"
        );
        assert_eq!(composer_line(""), "");
    }

    #[test]
    fn shell_builds_the_disconnected_empty_state_without_panicking() {
        let shared = Arc::new(Mutex::new(QuickAiState::new()));
        let element = quick_ai_shell(Arc::clone(&shared), gpui::ScrollHandle::new());
        // Building the tree touches every palette/radius lookup in the empty
        // state, the composer and the footer; a panic here is a render bug.
        let _ = element.into_any_element();
    }

    #[test]
    fn shell_builds_a_transcript_with_code_tables_and_citations() {
        use crate::desktop_shell::QuickAiTurn;

        let blocks = parse_ui_blocks(
            "## Why it fails\n\nThe error is a missing key.\n\n- read it\n- fix it\n\n\
             ```rust\nfn main() {}\n```\n\n> [!TIP]\n> Keep it crisp.\n\n\
             | Key | Value |\n| --- | --- |\n| a | 1 |\n| b | 2 |\n",
        );
        assert!(blocks.len() > 3, "the fixture must exercise several blocks");

        let turn = QuickAiTurn {
            user: "why does a|b fail?".to_owned(),
            assistant: "Because a|b is a pipe.".to_owned(),
            blocks,
            model: zug_ai::ModelRef::new("test", "test-model"),
            citations: vec![
                WebCitation {
                    title: "Safe source".to_owned(),
                    url: "https://example.com/story?a=1&b=2".to_owned(),
                    snippet: String::new(),
                },
                WebCitation {
                    title: "Unsafe source".to_owned(),
                    url: "javascript:alert(1)".to_owned(),
                    snippet: String::new(),
                },
            ],
            had_image: true,
        };

        let mut state = QuickAiState::new();
        state.turns = Arc::new(vec![turn]);
        state.pending = true;
        state.streaming_prompt = "and the next one".to_owned();
        state.streaming_text = "Streaming an answer".to_owned();
        state.model_picker_open = true;
        state.notice = Some("Web grounding is off.".to_owned());

        let shared = Arc::new(Mutex::new(state));
        let element = quick_ai_shell(Arc::clone(&shared), gpui::ScrollHandle::new());
        let _ = element.into_any_element();
    }
}
