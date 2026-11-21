//! `@` context mentions & attachments (AI-07): the menu that feeds Quick AI.
//!
//! The `@` menu offers a fixed set of sources — focused window, selected
//! text, screenshot of the selected area or the whole screen, clipboard,
//! a file from the index, the text of a chosen window, and the active
//! browser tab. [`parse_mentions`] finds `@name` tokens in a prompt,
//! [`expand_mentions`] resolves them through a [`ContextResolver`] and
//! returns the prompt with the attachments ready to send.
//!
//! The Win32 seam: window text (UIA `TextPattern`) and screen capture
//! (`BitBlt`) live behind [`WindowTextReader`] / [`ScreenCapture`], and
//! every real call is gated behind [`zug_platform::skip_if_dry_run`] with
//! an `applied()` record outside dry-run — so lab/tests never read a real
//! window or take a real screenshot. Tests use [`FakeContextResolver`]
//! (canned text + image bytes); PNG fixtures are validated with the
//! `image` crate ([`png_info`]) without any capture happening.
//!
//! Pure parsing + PNG validation is offline-testable; the capture/read
//! backends are the only OS-touching parts and they are dry-run gated.

use crate::AiError;

/// Maximum characters kept from one text attachment (files / window text
/// are truncated so a huge document cannot blow the prompt budget).
pub const MAX_ATTACHMENT_CHARS: usize = 12_000;

/// One `@` source the menu can offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionKind {
    /// `@focused-window` — text of the foreground window.
    FocusedWindow,
    /// `@selected-text` — the current selection.
    SelectedText,
    /// `@screenshot-area` — capture of the user-selected rectangle.
    ScreenshotArea,
    /// `@screenshot-screen` — capture of the whole screen.
    ScreenshotScreen,
    /// `@clipboard` — the clipboard contents.
    Clipboard,
    /// `@file <path>` — a file from the Zug index.
    File {
        /// File path exactly as typed (never read until resolved).
        path: String,
    },
    /// `@window <title>` — text of the window whose title matches.
    Window {
        /// Window-title fragment, as typed.
        title: String,
    },
    /// `@tab` — the active browser tab (title + URL).
    Tab,
}

impl MentionKind {
    /// Stable menu id (the token text without `@`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FocusedWindow => "focused-window",
            Self::SelectedText => "selected-text",
            Self::ScreenshotArea => "screenshot-area",
            Self::ScreenshotScreen => "screenshot-screen",
            Self::Clipboard => "clipboard",
            Self::File { .. } => "file",
            Self::Window { .. } => "window",
            Self::Tab => "tab",
        }
    }

    /// Whether resolving this mention reads from the machine (a file path
    /// or a window title is user-typed and needs a backend lookup).
    pub fn needs_lookup(&self) -> bool {
        matches!(self, Self::File { .. } | Self::Window { .. })
    }

    /// Short menu label shown in the `@` picker.
    pub fn menu_label(&self) -> &'static str {
        match self {
            Self::FocusedWindow => "Focused Window",
            Self::SelectedText => "Selected Text",
            Self::ScreenshotArea => "Screenshot — Selected Area",
            Self::ScreenshotScreen => "Screenshot — Entire Screen",
            Self::Clipboard => "Clipboard",
            Self::File { .. } => "File",
            Self::Window { .. } => "Window",
            Self::Tab => "Browser Tab",
        }
    }
}

/// Every mention the `@` menu offers, in picker order.
pub fn mention_menu() -> Vec<MentionKind> {
    vec![
        MentionKind::FocusedWindow,
        MentionKind::SelectedText,
        MentionKind::ScreenshotArea,
        MentionKind::ScreenshotScreen,
        MentionKind::Clipboard,
        MentionKind::File {
            path: String::new(),
        },
        MentionKind::Window {
            title: String::new(),
        },
        MentionKind::Tab,
    ]
}

/// One patch: `start..end` in the prompt is the mention token and `kind` is
/// what it resolved to (byte offsets, like `str::find` results).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    /// Byte offset of `@` in the prompt.
    pub start: usize,
    /// Byte offset just past the token (and its trailing argument).
    pub end: usize,
    /// Which source this token names.
    pub kind: MentionKind,
}

/// Parses `@name` tokens out of `prompt`, in order.
///
/// Rules: a mention starts at `@` followed immediately by a letter; the
/// name is `[a-z-]+` (case-insensitive). `@file` and `@window` take one
/// whitespace-delimited argument — or a double-quoted one for paths with
/// spaces (`@file "my notes.txt"`); anything after the argument is user
/// prose. A bare `@` or an unknown name is literal text, not a mention
/// (so an email address never becomes an attachment).
pub fn parse_mentions(prompt: &str) -> Vec<Mention> {
    let bytes = prompt.as_bytes();
    let mut mentions = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }
        // Name = [a-z-] after the '@'.
        let name_start = i + 1;
        let mut j = name_start;
        while j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'-') {
            j += 1;
        }
        if j == name_start {
            i += 1;
            continue;
        }
        let name = prompt[name_start..j].to_ascii_lowercase();
        match name.as_str() {
            "focused-window" | "selected-text" | "screenshot-area" | "screenshot-screen"
            | "clipboard" | "tab" => {
                let kind = match name.as_str() {
                    "focused-window" => MentionKind::FocusedWindow,
                    "selected-text" => MentionKind::SelectedText,
                    "screenshot-area" => MentionKind::ScreenshotArea,
                    "screenshot-screen" => MentionKind::ScreenshotScreen,
                    "clipboard" => MentionKind::Clipboard,
                    _ => MentionKind::Tab,
                };
                mentions.push(Mention {
                    start: i,
                    end: j,
                    kind,
                });
                i = j;
            }
            "file" | "window" => {
                // The argument is one whitespace-delimited token, or a
                // double-quoted span (for paths with spaces). The rest of
                // the prompt stays user prose.
                let rest = &prompt[j..];
                let trimmed = rest.trim_start();
                let lead = rest.len() - trimmed.len();
                let (arg, consumed) = if let Some(quoted) = trimmed.strip_prefix('"') {
                    match quoted.find('"') {
                        Some(close) => (quoted[..close].to_owned(), lead + close + 2),
                        None => (String::new(), lead + 1),
                    }
                } else {
                    let stop = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
                    (trimmed[..stop].to_owned(), lead + stop)
                };
                if arg.is_empty() {
                    // `@file` with no argument is not a mention.
                    i = j;
                    continue;
                }
                let end = j + consumed;
                let kind = if name == "file" {
                    MentionKind::File { path: arg }
                } else {
                    MentionKind::Window { title: arg }
                };
                mentions.push(Mention {
                    start: i,
                    end,
                    kind,
                });
                i = end;
            }
            _ => {
                // Unknown name: literal text, keep scanning past it.
                i = j;
            }
        }
    }
    mentions
}

/// One resolved attachment, ready to splice into the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attachment {
    /// Inline text (window text, selection, clipboard, file, tab).
    Text(String),
    /// PNG bytes (screenshots), validated by [`png_info`].
    Image(Vec<u8>),
}

impl Attachment {
    /// Whether this attachment carries no content.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
            Self::Image(bytes) => bytes.is_empty(),
        }
    }

    /// The text block prepended to the user prompt for this attachment.
    pub fn render(&self) -> String {
        match self {
            Self::Text(text) => format!("Context:\n{text}\n\n"),
            Self::Image(bytes) => {
                // The bytes themselves travel on the wire as an image
                // part (provider adapters handle that); the text side is
                // just a marker so text-only logging stays sane.
                format!("[attached screenshot: {} PNG bytes]\n\n", bytes.len())
            }
        }
    }
}

/// The result of [`expand_mentions`]: the user's own words plus the
/// resolved attachments, in mention order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextBundle {
    /// The prompt with mention tokens removed (collapse kept, not eaten).
    pub prompt: String,
    /// Resolved attachments in left-to-right mention order.
    pub attachments: Vec<Attachment>,
}

impl ContextBundle {
    /// The full text sent to the model: attachments first, then the user's
    /// own prompt (so the model sees context before the question).
    pub fn render(&self) -> String {
        let mut out = String::new();
        for attachment in &self.attachments {
            out.push_str(&attachment.render());
        }
        out.push_str(self.prompt.trim());
        out
    }
}

/// The resolver seam: turns a [`MentionKind`] into an [`Attachment`].
/// Production resolves through UIA / `BitBlt` / the file index; tests and
/// lab use [`FakeContextResolver`].
pub trait ContextResolver: Send + Sync {
    /// Resolves one mention.
    fn resolve(&self, kind: &MentionKind) -> Result<Attachment, AiError>;
}

/// Resolves every mention in `prompt` through `resolver`.
pub fn expand_mentions(
    prompt: &str,
    resolver: &dyn ContextResolver,
) -> Result<ContextBundle, AiError> {
    let mentions = parse_mentions(prompt);
    let mut attachments = Vec::with_capacity(mentions.len());
    for mention in &mentions {
        attachments.push(resolver.resolve(&mention.kind)?);
    }
    // Prompt = the original with mention tokens excised.
    let mut body = String::with_capacity(prompt.len());
    let mut cursor = 0;
    for mention in &mentions {
        body.push_str(&prompt[cursor..mention.start]);
        cursor = mention.end;
    }
    body.push_str(&prompt[cursor..]);
    Ok(ContextBundle {
        prompt: body.trim().to_owned(),
        attachments,
    })
}

/// Truncates `text` to [`MAX_ATTACHMENT_CHARS`] chars on a char boundary.
pub fn truncate_text(text: &str) -> String {
    if text.chars().count() <= MAX_ATTACHMENT_CHARS {
        return text.to_owned();
    }
    text.chars().take(MAX_ATTACHMENT_CHARS).collect()
}

/// Decodes raw image bytes (e.g. Windows clipboard BMP / DIB or PNG),
/// downscales to at most `max_width` pixels wide, and encodes as PNG.
pub fn image_bytes_to_downscaled_png(bytes: &[u8], max_width: u32) -> Result<Vec<u8>, AiError> {
    if bytes.is_empty() {
        return Err(AiError::parse("empty image bytes"));
    }
    let img = image::load_from_memory(bytes)
        .map_err(|err| AiError::parse(format!("invalid clipboard image: {err}")))?;
    let resized = if max_width > 0 && img.width() > max_width {
        let new_h =
            ((img.height() as u64 * max_width as u64) / img.width().max(1) as u64).max(1) as u32;
        img.resize_exact(max_width, new_h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut out = Vec::new();
    resized
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|err| AiError::parse(format!("png encode failed: {err}")))?;
    Ok(out)
}

/// Validates that `bytes` decode as a PNG and reports its dimensions.
/// Screenshots are PNG-fixture-tested with the `image` crate; a bad or
/// empty blob is an error rather than a silent blank attachment.
pub fn png_info(bytes: &[u8]) -> Result<(u32, u32), AiError> {
    if bytes.is_empty() {
        return Err(AiError::parse("empty screenshot bytes"));
    }
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| AiError::parse(format!("screenshot is not a readable image: {err}")))
        .and_then(|view| {
            view.into_dimensions()
                .map_err(|err| AiError::parse(format!("screenshot has no dimensions: {err}")))
        })
}

// ---- Win32 seams (all dry-run gated) -------------------------------------

/// Reads window text via UIA `TextPattern` (AI-07 `@window` /
/// `@focused-window`). Production walks the UIA tree; the trait keeps
/// lab/tests on the fake.
pub trait WindowTextReader: Send + Sync {
    /// Returns the readable text of the window titled `title` (or the
    /// focused window when `title` is empty).
    fn read_window_text(&self, title: &str) -> Result<String, AiError>;
}

/// Captures screen regions via `BitBlt` (AI-07 screenshots). Returns PNG
/// bytes. `BitBltCapture` is the production impl; the dry-run branch
/// never reaches the OS.
pub trait ScreenCapture: Send + Sync {
    /// Captures the rectangle (`None` = the whole screen) as PNG bytes.
    fn capture_png(&self, rect: Option<(i32, i32, i32, i32)>) -> Result<Vec<u8>, AiError>;
}

/// Production [`ScreenCapture`] over `BitBlt`: `GetDC` → `BitBlt(SRCCOPY)`
/// into a compatible bitmap → DIB bits → `image` PNG encode.
///
/// Gated by [`zug_platform::skip_if_dry_run`] — under lab / dry-run the
/// intent is recorded (dimensions only, never pixel data) and an
/// [`AiError::Offline`] is returned, so no capture ever happens in tests.
#[derive(Debug, Default)]
pub struct BitBltCapture;

impl BitBltCapture {
    /// The production capturer (stateless).
    pub fn new() -> Self {
        Self
    }

    /// Dry-run-aware capture: records the intent, then captures for real
    /// outside dry-run and records the applied call.
    pub fn capture(&self, rect: Option<(i32, i32, i32, i32)>) -> Result<Vec<u8>, AiError> {
        let (width, height) = match rect {
            Some((_, _, w, h)) => (w.max(1), h.max(1)),
            None => (1920, 1080),
        };
        if zug_platform::skip_if_dry_run("BitBlt", format!("width={width} height={height}")) {
            return Err(AiError::offline(
                "screenshot capture blocked in dry-run/lab",
            ));
        }
        #[cfg(windows)]
        {
            let bytes = bit_blt_real(width, height)?;
            zug_platform::applied().record("BitBlt", format!("width={width} height={height} ok"));
            Ok(bytes)
        }
        #[cfg(not(windows))]
        {
            Err(AiError::unsupported(
                "BitBlt capture is only available on Windows",
            ))
        }
    }
}

impl ScreenCapture for BitBltCapture {
    fn capture_png(&self, rect: Option<(i32, i32, i32, i32)>) -> Result<Vec<u8>, AiError> {
        self.capture(rect)
    }
}

/// Captures the active (cursor/primary) monitor as a PNG, downscaled to
/// at most `max_width` pixels wide (e.g. 1280) so vision uploads stay
/// fast and lightweight. `max_width == 0` keeps full resolution.
///
/// Dry-run gated via [`zug_platform::skip_if_dry_run`] (`"BitBlt"` +
/// the requested width): under lab / dry-run an [`AiError::offline`]
/// is returned and no capture happens. On Windows the monitor size
/// comes from `GetDeviceCaps` (`DESKTOPHORZRES` / `DESKTOPVERTRES`,
/// `Win32_Graphics_Gdi` — already a dependency); elsewhere this is an
/// [`AiError::unsupported`].
pub fn capture_active_monitor_png(max_width: u32) -> Result<Vec<u8>, AiError> {
    if zug_platform::skip_if_dry_run("BitBlt", format!("max_width={max_width}")) {
        return Err(AiError::offline(
            "screenshot capture blocked in dry-run/lab",
        ));
    }
    #[cfg(windows)]
    {
        let (width, height) = screen_dimensions();
        let bytes = BitBltCapture::new().capture(Some((0, 0, width, height)))?;
        downscale_png_if_needed(&bytes, max_width)
    }
    #[cfg(not(windows))]
    {
        Err(AiError::unsupported(
            "monitor capture is only available on Windows",
        ))
    }
}

/// If `png_bytes` decodes to an image wider than `max_width`, returns a
/// downscaled (Triangle-filtered, aspect-preserved) re-encode; otherwise
/// returns the original bytes unchanged. Pure: offline-testable without
/// any capture. `max_width == 0` disables downscaling.
pub fn downscale_png_if_needed(png_bytes: &[u8], max_width: u32) -> Result<Vec<u8>, AiError> {
    if png_bytes.is_empty() {
        return Err(AiError::parse("empty screenshot bytes"));
    }
    let image = image::ImageReader::new(std::io::Cursor::new(png_bytes))
        .with_guessed_format()
        .map_err(|err| AiError::parse(format!("screenshot is not a readable image: {err}")))
        .and_then(|view| {
            view.decode()
                .map_err(|err| AiError::parse(format!("screenshot decode failed: {err}")))
        })?;
    let (width, height) = (image.width(), image.height());
    if max_width == 0 || width <= max_width {
        return Ok(png_bytes.to_vec());
    }
    let new_height = ((height as u64 * max_width as u64) / width as u64).max(1) as u32;
    let resized = image::imageops::resize(
        &image.to_rgba8(),
        max_width,
        new_height,
        image::imageops::FilterType::Triangle,
    );
    encode_png(max_width, new_height, resized.as_raw())
}

/// Primary-monitor size via `GetDeviceCaps` (GDI `DESKTOPHORZRES` /
/// `DESKTOPVERTRES`), falling back to 1920×1080 when the query fails.
#[cfg(windows)]
fn screen_dimensions() -> (i32, i32) {
    use windows::Win32::Graphics::Gdi::{
        GetDC, GetDeviceCaps, ReleaseDC, DESKTOPHORZRES, DESKTOPVERTRES,
    };
    // SAFETY: the DC from GetDC(None) is borrowed once for the two
    // GetDeviceCaps queries and released immediately after.
    let (width, height) = unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return (1920, 1080);
        }
        let width = GetDeviceCaps(Some(dc), DESKTOPHORZRES);
        let height = GetDeviceCaps(Some(dc), DESKTOPVERTRES);
        let _ = ReleaseDC(None, dc);
        (width, height)
    };
    if width > 0 && height > 0 {
        (width, height)
    } else {
        (1920, 1080)
    }
}

#[cfg(windows)]
fn bit_blt_real(width: i32, height: i32) -> Result<Vec<u8>, AiError> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
    };

    if width <= 0 || height <= 0 {
        return Err(AiError::parse("screenshot dimensions must be positive"));
    }
    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was returned by `GetDC(None)` and is released once.
                unsafe {
                    let _ = ReleaseDC(None, self.0);
                }
            }
        }
    }
    struct MemDc(HDC);
    impl Drop for MemDc {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created by `CreateCompatibleDC` and is deleted once.
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }
    struct SelectedDib {
        dc: HDC,
        prev: HGDIOBJ,
        dib: HBITMAP,
    }
    impl Drop for SelectedDib {
        fn drop(&mut self) {
            // SAFETY: restore prior GDI selection before deleting `self.dib`.
            unsafe {
                if !self.prev.is_invalid() {
                    let _ = SelectObject(self.dc, self.prev);
                }
                if !self.dib.is_invalid() {
                    let _ = DeleteObject(self.dib.into());
                }
            }
        }
    }

    // SAFETY: every GDI handle is owned by an RAII guard and cleaned up even on error.
    // `CreateDIBSection` allocates width*height*4 readable bytes checked non-null before copy.
    let mut rgba = unsafe {
        let screen_dc = ScreenDc(GetDC(None));
        if screen_dc.0.is_invalid() {
            return Err(AiError::network("GetDC failed for screenshot"));
        }
        let mem_dc = MemDc(CreateCompatibleDC(Some(screen_dc.0)));
        if mem_dc.0.is_invalid() {
            return Err(AiError::network("CreateCompatibleDC failed for screenshot"));
        }
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(
            Some(mem_dc.0),
            &info,
            windows::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .map_err(|_| AiError::network("CreateDIBSection failed for screenshot"))?;
        let previous = SelectObject(mem_dc.0, dib.into());
        let _selected = SelectedDib {
            dc: mem_dc.0,
            prev: previous,
            dib,
        };
        BitBlt(
            mem_dc.0,
            0,
            0,
            width,
            height,
            Some(screen_dc.0),
            0,
            0,
            SRCCOPY,
        )
        .map_err(|_| AiError::network("BitBlt failed for screenshot"))?;
        if bits.is_null() {
            return Err(AiError::network(
                "CreateDIBSection returned null pixel buffer",
            ));
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| AiError::parse("screenshot buffer size overflow"))?;
        let mut rgba = vec![0u8; byte_len];
        std::ptr::copy_nonoverlapping(bits as *const u8, rgba.as_mut_ptr(), byte_len);
        rgba
    };
    // BGRA → RGBA swap for the PNG encoder.
    for chunk in rgba.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    encode_png(width as u32, height as u32, &rgba)
}

/// Encodes RGBA pixels as a PNG (the `image` crate's high-level
/// `write_to`, mirroring the capture path in `zug-clip`).
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, AiError> {
    let image = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| AiError::parse("RGBA buffer does not match dimensions"))?;
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|err| AiError::parse(format!("PNG encode failed: {err}")))?;
    Ok(out)
}

// ---- fake (tests / lab) ----------------------------------------------------

/// In-memory [`ContextResolver`] for tests / lab: canned text per kind
/// plus canned PNG bytes, and it records which kinds were resolved so
/// scenarios can assert the menu wired through.
#[derive(Debug, Default)]
pub struct FakeContextResolver {
    /// Text returned for text-ish kinds (keyed by [`MentionKind::as_str`]).
    texts: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// PNG bytes returned for screenshot kinds.
    png: std::sync::Mutex<Vec<u8>>,
    /// Kinds resolved so far, in order.
    requested: std::sync::Mutex<Vec<String>>,
}

impl FakeContextResolver {
    /// An empty fake (every text kind resolves to `""`, screenshots to an
    /// empty error unless [`Self::with_png`] was used).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: text for one kind id (see [`MentionKind::as_str`]).
    pub fn with_text(self, kind: &str, text: impl Into<String>) -> Self {
        self.texts
            .lock()
            .expect("fake context texts")
            .insert(kind.to_owned(), text.into());
        self
    }

    /// Builder: PNG bytes returned for screenshot kinds.
    pub fn with_png(self, bytes: Vec<u8>) -> Self {
        *self.png.lock().expect("fake context png") = bytes;
        self
    }

    /// Kinds resolved so far.
    pub fn requested(&self) -> Vec<String> {
        self.requested
            .lock()
            .expect("fake context requested")
            .clone()
    }
}

impl ContextResolver for FakeContextResolver {
    fn resolve(&self, kind: &MentionKind) -> Result<Attachment, AiError> {
        self.requested
            .lock()
            .expect("fake context requested")
            .push(kind.as_str().to_owned());
        match kind {
            MentionKind::ScreenshotArea | MentionKind::ScreenshotScreen => {
                let bytes = self.png.lock().expect("fake context png").clone();
                if bytes.is_empty() {
                    return Err(AiError::parse("fake screenshot has no PNG bytes"));
                }
                png_info(&bytes)?;
                Ok(Attachment::Image(bytes))
            }
            _ => {
                let name = kind.as_str();
                let text = self
                    .texts
                    .lock()
                    .expect("fake context texts")
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                Ok(Attachment::Text(truncate_text(&text)))
            }
        }
    }
}

/// A 1×1 transparent PNG fixture, built once by the `image` crate (no
/// OS call; used by tests and the fake resolver).
pub fn fixture_png() -> Vec<u8> {
    encode_png(1, 1, &[0, 0, 0, 0]).expect("1x1 PNG fixture encodes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_mention_kinds_in_order() {
        let prompt = "summarize @focused-window and @selected-text @tab";
        let mentions = parse_mentions(prompt);
        assert_eq!(mentions.len(), 3);
        assert_eq!(mentions[0].kind, MentionKind::FocusedWindow);
        assert_eq!(mentions[1].kind, MentionKind::SelectedText);
        assert_eq!(mentions[2].kind, MentionKind::Tab);
        for mention in &mentions {
            assert!(prompt[mention.start..].starts_with('@'));
        }
    }

    #[test]
    fn parses_file_and_window_with_spacey_arguments() {
        let prompt = "diff @file C:\\Users\\me\\notes.txt with @window Cargo.toml please";
        let mentions = parse_mentions(prompt);
        assert_eq!(mentions.len(), 2);
        assert_eq!(
            mentions[0].kind,
            MentionKind::File {
                path: "C:\\Users\\me\\notes.txt".to_owned()
            }
        );
        assert_eq!(
            mentions[1].kind,
            MentionKind::Window {
                title: "Cargo.toml".to_owned()
            }
        );
    }

    #[test]
    fn quoted_file_arguments_keep_their_spaces() {
        let mentions = parse_mentions("summarize @file \"my notes.txt\" please");
        assert_eq!(mentions.len(), 1);
        assert_eq!(
            mentions[0].kind,
            MentionKind::File {
                path: "my notes.txt".to_owned()
            }
        );
    }

    #[test]
    fn unknown_names_and_bare_at_are_literal_text() {
        assert!(parse_mentions("mail me at bob@example.com").is_empty());
        assert!(parse_mentions("ping @unknown-thing").is_empty());
        assert!(parse_mentions("nothing here @").is_empty());
        assert!(
            parse_mentions("@file").is_empty(),
            "no argument, no mention"
        );
    }

    #[test]
    fn mention_menu_lists_every_spec_source() {
        let ids: Vec<&str> = mention_menu().iter().map(|kind| kind.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "focused-window",
                "selected-text",
                "screenshot-area",
                "screenshot-screen",
                "clipboard",
                "file",
                "window",
                "tab"
            ]
        );
    }

    #[test]
    fn truncate_text_caps_on_char_boundary() {
        let long = "é".repeat(MAX_ATTACHMENT_CHARS + 10);
        assert_eq!(truncate_text(&long).chars().count(), MAX_ATTACHMENT_CHARS);
        assert_eq!(truncate_text("short"), "short");
    }

    #[test]
    fn png_fixture_validates_with_image_crate() {
        let bytes = fixture_png();
        assert_eq!(png_info(&bytes).unwrap(), (1, 1));
        assert!(png_info(&[0, 1, 2, 3]).is_err(), "not a PNG");
        assert!(png_info(&[]).is_err(), "empty is an error");
    }

    #[test]
    fn fake_resolver_expands_prompt_and_records_kinds() {
        let resolver = FakeContextResolver::new()
            .with_text("selected-text", "the selected words")
            .with_text("tab", "Example — https://example.com/page")
            .with_png(fixture_png());
        let bundle = expand_mentions(
            "explain @selected-text and @screenshot-screen please @tab",
            &resolver,
        )
        .unwrap();
        assert_eq!(
            resolver.requested(),
            vec!["selected-text", "screenshot-screen", "tab"]
        );
        assert_eq!(bundle.attachments.len(), 3);
        assert_eq!(
            bundle.attachments[0],
            Attachment::Text("the selected words".to_owned())
        );
        assert!(matches!(bundle.attachments[1], Attachment::Image(_)));
        assert!(bundle.prompt.contains("explain"));
        assert!(bundle.prompt.contains("please"));
        assert!(!bundle.prompt.contains('@'));
        let rendered = bundle.render();
        assert!(rendered.contains("the selected words"));
        assert!(rendered.contains("Example — https://example.com/page"));
    }

    #[test]
    fn fake_resolver_file_lookup_truncates_long_files() {
        let big = "x".repeat(MAX_ATTACHMENT_CHARS * 2);
        let resolver = FakeContextResolver::new().with_text("file", big);
        let bundle = expand_mentions("summarize @file notes.txt", &resolver).unwrap();
        match &bundle.attachments[0] {
            Attachment::Text(text) => assert_eq!(text.chars().count(), MAX_ATTACHMENT_CHARS),
            Attachment::Image(_) => panic!("file must resolve to text"),
        }
    }

    #[test]
    fn downscale_png_shrinks_only_when_wider_than_max() {
        // Synthetic 200x100 opaque image — no capture involved.
        let rgba = vec![42u8; 200 * 100 * 4];
        let wide = encode_png(200, 100, &rgba).unwrap();
        assert_eq!(png_info(&wide).unwrap(), (200, 100));
        let shrunk = downscale_png_if_needed(&wide, 50).unwrap();
        assert_eq!(png_info(&shrunk).unwrap(), (50, 25));
        // Narrower than max, and max_width == 0: byte-identical output.
        assert_eq!(downscale_png_if_needed(&wide, 1280).unwrap(), wide);
        assert_eq!(downscale_png_if_needed(&wide, 0).unwrap(), wide);
        assert_eq!(
            downscale_png_if_needed(&fixture_png(), 1280).unwrap(),
            fixture_png()
        );
        // Garbage is an error, never a panic.
        assert!(downscale_png_if_needed(&[1, 2, 3], 100).is_err());
        assert!(downscale_png_if_needed(&[], 100).is_err());
    }

    #[test]
    fn active_monitor_capture_is_dry_run_gated_and_never_touches_os() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let err = capture_active_monitor_png(1280).expect_err("dry-run must block capture");
        assert!(matches!(err, AiError::Offline(_)), "got: {err}");
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "BitBlt"),
            "dry-run must record the BitBlt intent: {log:?}"
        );
    }

    #[test]
    fn bit_blt_capture_is_dry_run_gated_and_never_touches_os() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let capture = BitBltCapture::new();
        let err = capture
            .capture(None)
            .expect_err("dry-run must block capture");
        assert!(matches!(err, AiError::Offline(_)), "got: {err}");
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "BitBlt"),
            "dry-run must record the BitBlt intent: {log:?}"
        );
    }
}
