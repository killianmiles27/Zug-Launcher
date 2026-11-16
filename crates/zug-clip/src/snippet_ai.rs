//! Snippet drafts + AI payloads (CLIP-11).
//!
//! A clip becomes a snippet draft ([`SnippetDraft`], persisted with
//! [`store.save_snippet`](crate::store::ClipboardStore::save_snippet))
//! or an "Ask Clipboard AI" / "Send to AI Chat" payload
//! ([`AskClipboardAiPayload`] / [`SendToAiChatPayload`]). The context
//! the AI receives is [`render_context`]: kind, source app, capture time
//! and the content (OCR text included for images). All builders are
//! pure so they are unit-tested without any AI provider.

use crate::item::{content_hash, ClipboardItem, FormatBlob};

/// A snippet draft: the clip saved as a reusable snippet (CLIP-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetDraft {
    /// Stable id (`snip_<16 hex>` of the title+body hash).
    pub id: String,
    /// Snippet title (default: first content line, capped).
    pub title: String,
    /// Snippet body (the clip content, markdown-safe).
    pub body: String,
    /// Item id this snippet came from.
    pub source_item: String,
    /// Creation time in Unix milliseconds.
    pub created_at_ms: i64,
}

/// "Ask Clipboard AI" payload (CLIP-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskClipboardAiPayload {
    /// The question (or the default prompt when none was given).
    pub prompt: String,
    /// Markdown context the AI answers against.
    pub context_markdown: String,
    /// Item id the question is about.
    pub item_id: String,
    /// Kind label of the item.
    pub kind_label: String,
    /// App the copy came from.
    pub source_app: String,
}

/// "Send to AI Chat" payload (CLIP-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendToAiChatPayload {
    /// Message opening the chat (includes the clip).
    pub message: String,
    /// Markdown context (same as the ask payload's).
    pub context_markdown: String,
}

impl SnippetDraft {
    /// Snippet id for a title+body+time triple.
    pub fn id_for(title: &str, body: &str, created_at_ms: i64) -> String {
        let blob = FormatBlob::new(
            "snippet",
            format!("{title}\0{body}\0{created_at_ms}").into_bytes(),
        );
        format!("snip_{}", content_hash(&[blob]))
    }
}

/// First non-empty line of `text`, capped at `max` chars.
fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let cut: String = line.chars().take(max).collect();
    cut
}

/// Build a snippet draft from a clip. `ocr_text` is the OCR text already
/// extracted for image items (CLIP-09), when available.
pub fn snippet_draft_for(
    item: &ClipboardItem,
    ocr_text: Option<&str>,
    now_ms: i64,
) -> SnippetDraft {
    let body = clip_content(item, ocr_text);
    let title = if let Some(line) = item
        .display_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    {
        line.to_owned()
    } else {
        let line = first_line(&body, 60);
        if line.is_empty() {
            format!("Clip {}", item.kind.label())
        } else {
            line
        }
    };
    let id = SnippetDraft::id_for(&title, &body, now_ms);
    SnippetDraft {
        id,
        title,
        body,
        source_item: item.id.clone(),
        created_at_ms: now_ms,
    }
}

/// The clip content: decoded text (or first file / format list) plus its
/// OCR text as a trailing quote.
pub fn clip_content(item: &ClipboardItem, ocr_text: Option<&str>) -> String {
    let content = item.preview();
    match ocr_text.filter(|text| !text.trim().is_empty()) {
        Some(ocr) if !content.contains(ocr.trim()) => {
            format!("{content}\n\n> (OCR) {}", ocr.trim())
        }
        _ => content,
    }
}

/// Build an "Ask Clipboard AI" payload for `item`. An empty question
/// becomes the default "Summarise what I copied" prompt.
pub fn ask_payload(
    item: &ClipboardItem,
    question: &str,
    ocr_text: Option<&str>,
) -> AskClipboardAiPayload {
    let prompt = {
        let question = question.trim();
        if question.is_empty() {
            "Summarise what I copied to the clipboard.".to_owned()
        } else {
            question.to_owned()
        }
    };
    AskClipboardAiPayload {
        prompt,
        context_markdown: render_context(item, ocr_text),
        item_id: item.id.clone(),
        kind_label: item.kind.label().to_owned(),
        source_app: item.source_app.clone(),
    }
}

/// Build a "Send to AI Chat" payload for `item`, opening the chat with
/// the clip pasted after `message` (default: "What is this?").
pub fn send_to_ai_payload(
    item: &ClipboardItem,
    message: &str,
    ocr_text: Option<&str>,
) -> SendToAiChatPayload {
    let opening = {
        let message = message.trim();
        if message.is_empty() {
            "What is this?".to_owned()
        } else {
            message.to_owned()
        }
    };
    let content = clip_content(item, ocr_text);
    SendToAiChatPayload {
        message: format!("{opening}\n\n{content}"),
        context_markdown: render_context(item, ocr_text),
    }
}

/// Markdown context for the AI: title, kind, source app, capture time,
/// content and OCR text. Deterministic (fixed clock text, not wall time
/// formatting beyond the stored instant).
pub fn render_context(item: &ClipboardItem, ocr_text: Option<&str>) -> String {
    let content = clip_content(item, ocr_text);
    let ocr = ocr_text.map(str::trim).unwrap_or("");
    let mut out = String::new();
    out.push_str(&format!("# {}\n", item.display_title()));
    out.push_str(&format!(
        "- Kind: {}\n- Source app: {}\n- Captured (unix ms): {}\n",
        item.kind.label(),
        item.source_app,
        item.captured_at_ms
    ));
    if !content.is_empty() {
        out.push_str(&format!("\n```\n{content}\n```\n"));
    }
    if !ocr.is_empty() && !content.contains(ocr) {
        out.push_str(&format!("\nOCR text:\n\n```\n{ocr}\n```\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{build_item, FormatBlob, FORMAT_UNICODE_TEXT};
    use crate::store::ClipboardStore;

    fn text_blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    fn text_item(text: &str, app: &str, captured_at_ms: i64) -> ClipboardItem {
        build_item(vec![text_blob(text)], app, captured_at_ms).expect("item")
    }

    #[test]
    fn snippet_draft_defaults_from_content() {
        let item = text_item("todo: hdr calibration screenshots", "Notepad++", 1000);
        let draft = snippet_draft_for(&item, None, 5000);
        assert_eq!(draft.title, "todo: hdr calibration screenshots");
        assert_eq!(draft.body, "todo: hdr calibration screenshots");
        assert_eq!(draft.source_item, item.id);
        assert_eq!(draft.created_at_ms, 5000);
        assert!(draft.id.starts_with("snip_"));

        // A rename becomes the title; OCR text joins the body.
        let mut renamed = text_item("body here", "App", 1);
        renamed.display_name = Some("My snippet".to_owned());
        let draft = snippet_draft_for(&renamed, Some("recognised words"), 6000);
        assert_eq!(draft.title, "My snippet");
        assert!(draft.body.contains("recognised words"));
        assert!(draft.body.contains("body here"));
    }

    #[test]
    fn ask_and_chat_payloads_carry_context() {
        let item = text_item("#4C8DFF", "Palette", 1234);
        let ask = ask_payload(&item, "What colour is this?", None);
        assert_eq!(ask.prompt, "What colour is this?");
        assert_eq!(ask.item_id, item.id);
        assert_eq!(ask.kind_label, "Colors");
        assert_eq!(ask.source_app, "Palette");
        assert!(ask.context_markdown.contains("#4C8DFF"));
        assert!(ask.context_markdown.contains("Palette"));

        let defaulted = ask_payload(&item, "  ", None);
        assert_eq!(
            defaulted.prompt,
            "Summarise what I copied to the clipboard."
        );

        let chat = send_to_ai_payload(&item, "", None);
        assert!(chat.message.starts_with("What is this?"));
        assert!(chat.message.contains("#4C8DFF"));
        assert_eq!(chat.context_markdown, defaulted.context_markdown);

        let custom = send_to_ai_payload(&item, "Explain", None);
        assert!(custom.message.starts_with("Explain"));
    }

    #[test]
    fn context_renders_ocr_section_for_images() {
        let image = image::GrayImage::from_pixel(2, 2, image::Luma([9u8]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("png encode");
        let item = build_item(vec![FormatBlob::new("PNG", bytes)], "ShareX", 42).expect("item");
        let context = render_context(&item, Some("hello from image"));
        assert!(context.contains("hello from image"));
        assert!(context.contains("Images"));
        assert!(context.contains("ShareX"));

        let no_ocr = render_context(&item, None);
        assert!(!no_ocr.contains("OCR text"));
        assert!(render_context(&item, Some("   ")).contains("Images"));
    }

    #[test]
    fn snippet_drafts_persist_and_list_newest_first() {
        let mut store = ClipboardStore::in_memory().expect("store");
        let first = text_item("first clip", "App", 1);
        let second = text_item("second clip", "App", 2);
        store.insert(&first).expect("insert");
        store.insert(&second).expect("insert");
        store
            .save_snippet(&snippet_draft_for(&first, None, 1000))
            .expect("save");
        store
            .save_snippet(&snippet_draft_for(&second, None, 2000))
            .expect("save");
        let listed = store.list_snippets().expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].title, "second clip");
        assert_eq!(listed[1].title, "first clip");
        // Re-saving the same draft replaces it (same id).
        store
            .save_snippet(&snippet_draft_for(&first, None, 1000))
            .expect("save");
        assert_eq!(store.list_snippets().expect("list").len(), 2);
    }
}
