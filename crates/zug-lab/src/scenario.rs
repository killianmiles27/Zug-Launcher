//! TOML scenario runner + contact sheet (LAB-05).
//!
//! A scenario is a TOML file in `lab/scenarios/*.toml` with steps
//! (`open`, `type`, `key`, `wait`, `shot`, ...) and asserts (`top`,
//! `row_count`, `contains`, `lint`, `perf`, ...). See [`parse_scenario`]
//! for the schema and [`build_contact_sheet`] for the labeled tile grid.
//! Scenarios using keys the runner does not implement yet (e.g. the
//! config-RPC keys in `lab/scenarios/data-01.toml`) are *pending*:
//! `cargo xtask lab` reports them instead of launching an instance.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use std::collections::BTreeSet;

/// Classifies a parse result for the runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScenarioStatus {
    Runnable,
    Pending(String),
    Invalid(String),
}

/// A parsed scenario file.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    pub id: String,
    pub title: String,
    pub fixtures: Vec<String>,
    pub steps: Vec<ScenarioStep>,
    pub asserts: Vec<ScenarioAssert>,
    pub source_path: Option<String>,
}

/// The result of [`parse_scenario`].
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedScenario {
    pub scenario: Option<Scenario>,
    pub status: ScenarioStatus,
    pub file_stem: String,
}

impl ParsedScenario {
    pub fn is_runnable(&self) -> bool {
        self.status == ScenarioStatus::Runnable && self.scenario.is_some()
    }
    pub fn is_pending(&self) -> bool {
        matches!(self.status, ScenarioStatus::Pending(_))
    }
    pub fn pending_reason(&self) -> Option<&str> {
        match &self.status {
            ScenarioStatus::Pending(reason) => Some(reason.as_str()),
            ScenarioStatus::Invalid(reason) => Some(reason.as_str()),
            ScenarioStatus::Runnable => None,
        }
    }
    pub fn display_id(&self) -> &str {
        self.scenario
            .as_ref()
            .map(|s| s.id.as_str())
            .unwrap_or(&self.file_stem)
    }
}

/// One `[[step]]` table.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScenarioStep {
    #[serde(default)]
    pub open: Option<bool>,
    #[serde(default)]
    pub close: Option<bool>,
    #[serde(default, rename = "type")]
    pub text: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub select: Option<usize>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub wait: Option<WaitValue>,
    #[serde(default)]
    pub shot: Option<String>,
    #[serde(default)]
    pub scale: Option<u8>,
    #[serde(default)]
    pub layout: Option<LayoutValue>,
    #[serde(default)]
    pub perf: Option<bool>,
    #[serde(default, rename = "sleep_ms")]
    pub sleep_ms: Option<u64>,
}

/// `wait = true | { idle = true }`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum WaitValue {
    Bool(bool),
    Table(WaitTable),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WaitTable {
    #[serde(default)]
    pub idle: Option<bool>,
}

/// `layout = true | "name"`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum LayoutValue {
    Bool(bool),
    Name(String),
}

/// One `[[assert]]` table.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScenarioAssert {
    #[serde(default)]
    pub top: Option<String>,
    #[serde(default)]
    pub row_count: Option<usize>,
    #[serde(default)]
    pub rows: Option<usize>,
    #[serde(default)]
    pub contains: Option<String>,
    #[serde(default, rename = "visible_text")]
    pub visible_text: Option<String>,
    #[serde(default, rename = "rows_contain")]
    pub rows_contain: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub selection: Option<usize>,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub actions_open: Option<bool>,
    #[serde(default)]
    pub not_in_top: Option<NotInTop>,
    #[serde(default)]
    pub lint: Option<String>,
    #[serde(default)]
    pub perf: Option<PerfAssert>,
    #[serde(default)]
    pub event: Option<AssertEvent>,
}

/// `not_in_top = { n = 5, titles = [...] }`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct NotInTop {
    pub n: usize,
    #[serde(default)]
    pub titles: Vec<String>,
}

/// `perf = { keystroke_to_results_ms = 8, ... }`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PerfAssert {
    #[serde(default)]
    pub keystroke_to_results_ms: Option<f64>,
    #[serde(default)]
    pub hotkey_to_present_ms: Option<f64>,
    #[serde(default)]
    pub hotkey_to_visible_ms_p95: Option<f64>,
    #[serde(default)]
    pub cold_start_ms: Option<f64>,
}

/// `event = { kind = "key", detail = "ctrl+k" }`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AssertEvent {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

const KNOWN_TOP: &[&str] = &[
    "id", "title", "fixtures", "steps", "asserts", "step", "assert",
];
const KNOWN_STEP: &[&str] = &[
    "open", "close", "type", "key", "select", "action", "wait", "shot", "scale", "layout", "perf",
    "sleep_ms",
];
const KNOWN_ASSERT: &[&str] = &[
    "top",
    "row_count",
    "rows",
    "contains",
    "visible_text",
    "rows_contain",
    "query",
    "selection",
    "view",
    "visible",
    "actions_open",
    "not_in_top",
    "lint",
    "perf",
    "event",
];

pub fn parse_scenario(text: &str, file_stem: &str, source_path: Option<&str>) -> ParsedScenario {
    let stem = file_stem.trim().to_owned();
    let value: Result<toml::Value, _> = toml::from_str(text);
    let Ok(table) = value else {
        let reason = unsupported_hint(text).unwrap_or_else(|| "invalid TOML".to_owned());
        if reason == "invalid TOML" {
            return parsed_invalid(stem, "invalid TOML".to_owned());
        }
        return ParsedScenario {
            scenario: None,
            status: ScenarioStatus::Pending(format!(
                "pending (unsupported keys: {reason}; strict TOML parse also failed)"
            )),
            file_stem: stem,
        };
    };
    let object = match table {
        toml::Value::Table(map) => map,
        _ => return parsed_invalid(stem, "scenario file must be a TOML table".to_owned()),
    };
    let mut unsupported: BTreeSet<String> = BTreeSet::new();
    for key in object.keys() {
        if !KNOWN_TOP.contains(&key.as_str()) {
            unsupported.insert(format!("top-level.{key}"));
        }
    }
    let steps_value = object
        .get("step")
        .cloned()
        .or_else(|| object.get("steps").cloned())
        .unwrap_or(toml::Value::Array(Vec::new()));
    let steps_table = match &steps_value {
        toml::Value::Array(items) => items.clone(),
        _ => return parsed_invalid(stem, "steps must be an array of tables".to_owned()),
    };
    for (index, step) in steps_table.iter().enumerate() {
        if let toml::Value::Table(map) = step {
            for key in map.keys() {
                if !KNOWN_STEP.contains(&key.as_str()) {
                    unsupported.insert(format!("step[{index}].{key}"));
                }
            }
        } else {
            return parsed_invalid(stem, format!("step[{index}] must be a table"));
        }
    }
    let asserts_value = object
        .get("assert")
        .cloned()
        .or_else(|| object.get("asserts").cloned())
        .unwrap_or(toml::Value::Array(Vec::new()));
    let asserts_table = match &asserts_value {
        toml::Value::Array(items) => items.clone(),
        _ => return parsed_invalid(stem, "asserts must be an array of tables".to_owned()),
    };
    for (index, assert) in asserts_table.iter().enumerate() {
        if let toml::Value::Table(map) = assert {
            for key in map.keys() {
                if !KNOWN_ASSERT.contains(&key.as_str()) {
                    unsupported.insert(format!("assert[{index}].{key}"));
                }
            }
        } else {
            return parsed_invalid(stem, format!("assert[{index}] must be a table"));
        }
    }
    let id = table_get_str(&object, "id").unwrap_or_else(|| stem.clone());
    if id.trim().is_empty() {
        return parsed_invalid(stem, "id must not be empty".to_owned());
    }
    let title = table_get_str(&object, "title").unwrap_or_else(|| id.clone());
    let fixtures = match object.get("fixtures") {
        Some(toml::Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect::<Vec<_>>(),
        Some(_) => return parsed_invalid(stem, "fixtures must be an array of strings".to_owned()),
        None => Vec::new(),
    };
    if !unsupported.is_empty() {
        let list = unsupported.into_iter().collect::<Vec<_>>().join(", ");
        return ParsedScenario {
            scenario: None,
            status: ScenarioStatus::Pending(format!(
                "uses keys the runner does not implement yet ({list}); covered by integration tests until the runner wires them"
            )),
            file_stem: stem,
        };
    }
    let steps: Vec<ScenarioStep> = match toml::Value::try_into(steps_value) {
        Ok(steps) => steps,
        Err(err) => return parsed_invalid(stem, format!("invalid step: {err}")),
    };
    let asserts: Vec<ScenarioAssert> = match toml::Value::try_into(asserts_value) {
        Ok(asserts) => asserts,
        Err(err) => return parsed_invalid(stem, format!("invalid assert: {err}")),
    };
    for (index, step) in steps.iter().enumerate() {
        let has_action = step.open.is_some()
            || step.close.is_some()
            || step.text.is_some()
            || step.key.is_some()
            || step.select.is_some()
            || step.action.is_some()
            || step.wait.is_some()
            || step.shot.is_some()
            || step.layout.is_some()
            || step.perf.is_some()
            || step.sleep_ms.is_some();
        if !has_action {
            return parsed_invalid(stem, format!("step[{index}] has no action"));
        }
        if let Some(scale) = step.scale {
            if !matches!(scale, 1 | 2) {
                return parsed_invalid(stem, format!("step[{index}] scale must be 1 or 2"));
            }
            if step.shot.is_none() {
                return parsed_invalid(stem, format!("step[{index}] sets scale without shot"));
            }
        }
        if let Some(name) = &step.shot {
            if name.trim().is_empty()
                || !name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            {
                return parsed_invalid(stem, format!("step[{index}] invalid shot name"));
            }
        }
    }
    ParsedScenario {
        scenario: Some(Scenario {
            id,
            title,
            fixtures,
            steps,
            asserts,
            source_path: source_path.map(str::to_owned),
        }),
        status: ScenarioStatus::Runnable,
        file_stem: stem,
    }
}

fn parsed_invalid(stem: String, reason: String) -> ParsedScenario {
    ParsedScenario {
        scenario: None,
        status: ScenarioStatus::Invalid(reason),
        file_stem: stem,
    }
}

fn table_get_str(map: &toml::map::Map<String, toml::Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn unsupported_hint(text: &str) -> Option<String> {
    const HINTS: &[&str] = &[
        "ensure_defaults",
        "save_app",
        "edit_config",
        "edit_config_raw",
        "reload",
        "save_snippets",
        "config_value",
        "comment_preserved",
        "parse_error_surfaced",
    ];
    let found: Vec<&str> = HINTS
        .iter()
        .copied()
        .filter(|key| text.contains(key))
        .collect();
    if found.is_empty() {
        None
    } else {
        Some(found.join(", "))
    }
}

/// Maps a scenario id to a valid lab instance name.
pub fn sanitize_lab_name(id: &str) -> String {
    let mut out = String::new();
    for ch in id.to_ascii_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' {
            out.push(ch);
        } else if ch == '_' {
            out.push('-');
        }
        if out.len() >= 64 {
            break;
        }
    }
    while out.starts_with('-') {
        out.remove(0);
    }
    if out.is_empty() {
        out.push_str("scenario");
    }
    out
}

pub fn scenario_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("toml"))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}

pub fn load_dir(dir: &Path) -> Vec<ParsedScenario> {
    scenario_files(dir)
        .iter()
        .map(|path| {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let source = path.display().to_string();
            match std::fs::read_to_string(path) {
                Ok(text) => parse_scenario(&text, &stem, Some(&source)),
                Err(err) => ParsedScenario {
                    scenario: None,
                    status: ScenarioStatus::Invalid(format!("cannot read scenario: {err}")),
                    file_stem: stem,
                },
            }
        })
        .collect()
}

pub fn matches_filter(scenario: &ParsedScenario, filter: Option<&str>) -> bool {
    match filter {
        None | Some("") => true,
        Some(pattern) => {
            scenario.display_id().contains(pattern) || scenario.file_stem.contains(pattern)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactSheetOptions {
    pub tile_width: u32,
    pub label_height: u32,
    pub columns: usize,
}

impl Default for ContactSheetOptions {
    fn default() -> Self {
        Self {
            tile_width: 375,
            label_height: 20,
            columns: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactSheet {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub labels: Vec<String>,
}

pub fn build_contact_sheet(
    items: &[(String, PathBuf)],
    out: &Path,
    options: &ContactSheetOptions,
) -> Result<ContactSheet, String> {
    if items.is_empty() {
        return Err("contact sheet needs at least one screenshot".to_owned());
    }
    if options.tile_width == 0 {
        return Err("contact sheet tile width must be positive".to_owned());
    }
    let columns = if options.columns == 0 {
        2
    } else {
        options.columns
    };
    let mut tiles: Vec<(String, image::DynamicImage)> = Vec::with_capacity(items.len());
    let mut tile_height: u32 = 0;
    for (label, path) in items {
        let image = image::open(path)
            .map_err(|err| format!("cannot decode screenshot {}: {err}", path.display()))?;
        let scaled = scale_to_width(&image, options.tile_width);
        tile_height = tile_height.max(scaled.height());
        tiles.push((label.clone(), scaled));
    }
    const PAD: u32 = 8;
    let rows = tiles.len().div_ceil(columns) as u32;
    let sheet_w = PAD * (columns as u32 + 1) + options.tile_width * columns as u32;
    let cell_h = options.label_height + PAD + tile_height;
    let sheet_h = PAD * (rows + 1) + cell_h * rows;
    let mut canvas = image::RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([10, 15, 31, 255]));
    for (index, (label, tile)) in tiles.iter().enumerate() {
        let col = (index % columns) as u32;
        let row = (index / columns) as u32;
        let tile_x = PAD + col * (options.tile_width + PAD);
        let cell_y = PAD + row * (cell_h + PAD);
        draw_text(
            &mut canvas,
            label,
            tile_x + 4,
            cell_y + 4,
            image::Rgba([233, 238, 248, 255]),
            2,
        );
        let tile_y = cell_y + options.label_height + PAD;
        // Screenshots carry semi-transparent / zero alpha in the window area
        // (D3D captures the acrylic surface, not a flattened frame). Raw
        // put_pixel would punch transparent holes that render white, so every
        // tile pixel is alpha-composited (straight-alpha Over, output
        // alpha=255) over the dark canvas instead.
        for (x, y, pixel) in tile.to_rgba8().enumerate_pixels() {
            let px = tile_x + x;
            let py = tile_y + y;
            if px < sheet_w && py < sheet_h {
                let dst = *canvas.get_pixel(px, py);
                canvas.put_pixel(px, py, blend_over(*pixel, dst));
            }
        }
        draw_rect_border(
            &mut canvas,
            tile_x,
            tile_y,
            tile.width(),
            tile.height(),
            image::Rgba([76, 141, 255, 255]),
        );
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
    }
    image::DynamicImage::ImageRgba8(canvas)
        .save(out)
        .map_err(|err| format!("cannot write {}: {err}", out.display()))?;
    Ok(ContactSheet {
        path: out.to_path_buf(),
        width: sheet_w,
        height: sheet_h,
        labels: tiles.iter().map(|(label, _)| label.clone()).collect(),
    })
}

/// Straight-alpha Over: `src` composited over `dst`, output alpha 255.
/// With an opaque canvas this is `src*srcA/255 + dst*(255-srcA)/255` per
/// channel, so fully transparent tile pixels keep the dark navy window
/// surface instead of rendering as white holes.
fn blend_over(src: image::Rgba<u8>, dst: image::Rgba<u8>) -> image::Rgba<u8> {
    let src_a = f32::from(src[3]) / 255.0;
    let dst_a = f32::from(dst[3]) / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0 {
        return image::Rgba([0, 0, 0, 255]);
    }
    let mut out = [0u8; 4];
    for channel in 0..3 {
        let premultiplied =
            f32::from(src[channel]) * src_a + f32::from(dst[channel]) * dst_a * (1.0 - src_a);
        out[channel] = ((premultiplied / out_a).round()).clamp(0.0, 255.0) as u8;
    }
    out[3] = 255;
    image::Rgba(out)
}

fn scale_to_width(image: &image::DynamicImage, width: u32) -> image::DynamicImage {
    if image.width() <= width {
        return image.clone();
    }
    let ratio = f64::from(width) / f64::from(image.width());
    let height = (f64::from(image.height()) * ratio).round().max(1.0) as u32;
    image.resize(width, height, image::imageops::FilterType::Triangle)
}

fn draw_rect_border(
    canvas: &mut image::RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: image::Rgba<u8>,
) {
    let (width, height) = canvas.dimensions();
    for i in 0..w {
        for (px, py) in [(x + i, y), (x + i, y + h - 1)] {
            if px < width && py < height {
                canvas.put_pixel(px, py, color);
            }
        }
    }
    for j in 0..h {
        for (px, py) in [(x, y + j), (x + w - 1, y + j)] {
            if px < width && py < height {
                canvas.put_pixel(px, py, color);
            }
        }
    }
}

pub fn draw_text(
    canvas: &mut image::RgbaImage,
    text: &str,
    x: u32,
    y: u32,
    color: image::Rgba<u8>,
    scale: u32,
) {
    let (width, height) = canvas.dimensions();
    let scale = scale.max(1);
    let mut cursor = x;
    for ch in text.chars() {
        let glyph = glyph(ch);
        for row in 0..5u32 {
            for col in 0..3u32 {
                if glyph[row as usize] & (1 << (2 - col)) != 0 {
                    let base_x = cursor + col * scale;
                    let base_y = y + row * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = base_x + dx;
                            let py = base_y + dy;
                            if px < width && py < height {
                                canvas.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        cursor += 4 * scale;
        if cursor >= width {
            break;
        }
    }
}

fn glyph(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 7, 5],
        'N' => [5, 7, 7, 7, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [6, 1, 2, 4, 7],
        '3' => [6, 1, 2, 1, 6],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 6, 1, 6],
        '6' => [3, 4, 6, 5, 2],
        '7' => [7, 1, 1, 2, 2],
        '8' => [2, 5, 2, 5, 2],
        '9' => [2, 5, 3, 1, 6],
        '-' => [0, 0, 7, 0, 0],
        '_' => [0, 0, 0, 0, 7],
        '.' => [0, 0, 0, 0, 2],
        '/' => [1, 1, 2, 4, 4],
        ':' => [0, 2, 0, 2, 0],
        ' ' => [0, 0, 0, 0, 0],
        '+' => [0, 2, 7, 2, 0],
        '#' => [5, 7, 5, 7, 5],
        _ => [7, 1, 1, 1, 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SMOKE: &str = "id = \"lab-05-smoke\"\ntitle = \"Smoke\"\n\n[[step]]\nopen = true\n\n[[step]]\ntype = \"hdr\"\n\n[[assert]]\ntop = \"Toggle HDR\"\n";
    #[test]
    fn parses_a_runnable_smoke_scenario() {
        let parsed = parse_scenario(SMOKE, "lab-05-smoke", None);
        assert_eq!(parsed.status, ScenarioStatus::Runnable, "{parsed:?}");
        let scenario = parsed.scenario.expect("scenario");
        assert_eq!(scenario.id, "lab-05-smoke");
        assert_eq!(scenario.steps.len(), 2);
        assert_eq!(scenario.steps[1].text.as_deref(), Some("hdr"));
    }
    #[test]
    fn marks_config_scenarios_pending() {
        let text =
            "id = \"data-01\"\n\n[[step]]\nopen = true\n\n[[step]]\nensure_defaults = true\n";
        let parsed = parse_scenario(text, "data-01", None);
        assert!(parsed.is_pending(), "{parsed:?}");
    }
    #[test]
    fn sanitizes_lab_names() {
        assert_eq!(sanitize_lab_name("lab-05-smoke"), "lab-05-smoke");
        assert_eq!(sanitize_lab_name("SRCH_02"), "srch-02");
        assert_eq!(sanitize_lab_name(""), "scenario");
    }
    #[test]
    fn filter_matches_id_or_stem() {
        let parsed = parse_scenario(SMOKE, "lab-05-smoke", None);
        assert!(matches_filter(&parsed, None));
        assert!(matches_filter(&parsed, Some("smoke")));
        assert!(!matches_filter(&parsed, Some("srch")));
    }
    #[test]
    fn contact_sheet_tiles_and_labels() {
        let dir = std::env::temp_dir().join(format!("zug-sheet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let first = dir.join("a.png");
        let second = dir.join("b.png");
        let out = dir.join("contact-sheet.png");
        image::RgbaImage::from_pixel(750, 474, image::Rgba([200, 40, 40, 255]))
            .save(&first)
            .expect("write a");
        image::RgbaImage::from_pixel(750, 474, image::Rgba([40, 40, 200, 255]))
            .save(&second)
            .expect("write b");
        let sheet = build_contact_sheet(
            &[
                ("smoke/hdr".to_owned(), first),
                ("smoke/actions".to_owned(), second),
            ],
            &out,
            &ContactSheetOptions::default(),
        )
        .expect("build sheet");
        assert!(out.is_file());
        assert_eq!(sheet.width, 774);
        assert_eq!(sheet.labels.len(), 2);
        let decoded = image::open(&out).expect("sheet decodes");
        assert_eq!(decoded.width(), sheet.width);
    }
    #[test]
    fn blend_over_composites_transparent_pixels() {
        let canvas_bg = image::Rgba([10, 15, 31, 255]);
        // Fully transparent source keeps the dark canvas exactly.
        assert_eq!(
            blend_over(image::Rgba([222, 222, 222, 0]), canvas_bg),
            canvas_bg,
        );
        // Fully opaque source wins.
        assert_eq!(
            blend_over(image::Rgba([200, 40, 40, 255]), canvas_bg),
            image::Rgba([200, 40, 40, 255]),
        );
        // Half-transparent white over dark navy is a dim blend, alpha 255.
        let blended = blend_over(image::Rgba([255, 255, 255, 128]), canvas_bg);
        assert_eq!(blended[3], 255);
        assert!(
            blended[0] > 100 && blended[0] < 160,
            "half white over navy should be mid-gray, got {blended:?}",
        );
    }
    #[test]
    fn contact_sheet_composites_transparent_tiles_over_dark_canvas() {
        let dir = std::env::temp_dir().join(format!("zug-sheet-alpha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Mimic a D3D shot: white-ish RGB under zero alpha (the white-hole case).
        let first = dir.join("a.png");
        let out = dir.join("contact-sheet.png");
        image::RgbaImage::from_pixel(750, 474, image::Rgba([222, 222, 222, 0]))
            .save(&first)
            .expect("write transparent shot");
        build_contact_sheet(
            &[("smoke/hdr".to_owned(), first)],
            &out,
            &ContactSheetOptions::default(),
        )
        .expect("build sheet");
        let decoded = image::open(&out).expect("sheet decodes").to_rgba8();
        // A tile-interior pixel (past the 1 px border) must be the opaque
        // dark navy canvas, not a transparent/white hole.
        let (w, h) = decoded.dimensions();
        assert_eq!((w, h), (774, decoded.height()));
        let interior = decoded.get_pixel(100, 100).0;
        assert_eq!(interior[3], 255);
        assert!(
            interior[0] <= 40 && interior[1] <= 45 && interior[2] <= 65,
            "transparent tile must composite to dark navy, got {interior:?}",
        );
    }
    #[test]
    fn draw_text_paints_pixels() {
        let mut canvas = image::RgbaImage::from_pixel(80, 20, image::Rgba([0, 0, 0, 255]));
        draw_text(
            &mut canvas,
            "A09-",
            2,
            2,
            image::Rgba([255, 255, 255, 255]),
            1,
        );
        let painted = canvas
            .pixels()
            .filter(|pixel| pixel.0 != [0, 0, 0, 255])
            .count();
        assert!(painted > 0);
    }
}
