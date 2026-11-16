//! Custom window commands: points / percentages / negative
//! offsets + `zug://wm/...` deeplinks (WIN-13), and the exact
//! `(x, y)` / `(w, h)` parsers behind WIN-10.
//!
//! A [`Dimension`] is either absolute points (pixels, negative
//! allowed so callers can offset in front of a monitor origin —
//! e.g. `-800` on a monitor at `1920` lands at `1120`, and `-100`
//! on the primary at `0` lands at `-100` for a left-hand monitor)
//! or a percentage of the work-area span. A [`CustomSpec`] names
//! `x`, `y`, `w`, `h`; [`CustomSpec::resolve`] turns it into the
//! visible [`WindowRect`] the executor moves with the usual
//! border compensation (`SetWindowPos`, `SW_RESTORE` first).
//!
//! Deeplinks look like:
//! * `zug://wm/move?x=100&y=100&w=800&h=600` — place with points.
//! * `zug://wm/left-half` — invoke a catalogue command id.
//! * `zug://wm/place?x=25%&y=25%&w=50%&h=50%` — place with percents
//!   (also `pos=100,100&size=800,600` shorthand).

use crate::types::{MonitorWorkArea, WindowRect};

/// One custom dimension: absolute points or a work-area percentage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dimension {
    /// Absolute pixels (negative offsets allowed).
    Points(i32),
    /// Percent of the work-area span (`50` = half).
    Percent(f64),
}

impl Eq for Dimension {}

impl std::hash::Hash for Dimension {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Dimension::Points(value) => {
                state.write_u8(0);
                value.hash(state);
            }
            Dimension::Percent(value) => {
                state.write_u8(1);
                value.to_bits().hash(state);
            }
        }
    }
}

impl Dimension {
    /// Resolves a position dimension against `origin..origin+span`.
    pub fn resolve_position(self, origin: i32, span: i32) -> i32 {
        match self {
            Dimension::Points(value) => origin + value,
            Dimension::Percent(percent) => {
                origin + ((percent / 100.0 * span as f64).round() as i32)
            }
        }
    }

    /// Resolves a size dimension against `span`.
    pub fn resolve_size(self, span: i32) -> i32 {
        match self {
            Dimension::Points(value) => value,
            Dimension::Percent(percent) => (percent / 100.0 * span as f64).round() as i32,
        }
    }

    /// Parses one dimension: `100`, `-800`, `50%`, `50` …
    /// Returns `None` for empty, non-numeric or non-finite text.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if let Some(percent) = text.strip_suffix('%') {
            let percent = percent.trim().parse::<f64>().ok()?;
            if !percent.is_finite() {
                return None;
            }
            return Some(Dimension::Percent(percent));
        }
        let value = text.parse::<i32>().ok()?;
        Some(Dimension::Points(value))
    }
}

/// A custom placement: `x`, `y`, `width`, `height`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomSpec {
    /// Left position.
    pub x: Dimension,
    /// Top position.
    pub y: Dimension,
    /// Width.
    pub width: Dimension,
    /// Height.
    pub height: Dimension,
}

impl CustomSpec {
    /// Centred half-size preset (`25%,25%,50%,50%`).
    pub fn centred_half() -> Self {
        Self {
            x: Dimension::Percent(25.0),
            y: Dimension::Percent(25.0),
            width: Dimension::Percent(50.0),
            height: Dimension::Percent(50.0),
        }
    }

    /// Resolves against `monitor` (sizes clamped to the work area).
    pub fn resolve(self, monitor: &MonitorWorkArea) -> WindowRect {
        WindowRect::new(
            self.x.resolve_position(monitor.left, monitor.width),
            self.y.resolve_position(monitor.top, monitor.height),
            self.width
                .resolve_size(monitor.width)
                .clamp(1, monitor.width.max(1)),
            self.height
                .resolve_size(monitor.height)
                .clamp(1, monitor.height.max(1)),
        )
    }
}

/// Parses an exact `(x, y)` / `(w, h)` pair: `100,100`, `100 100`
/// or `100x100` (WIN-10). Returns `None` on malformed input.
pub fn parse_pair(text: &str) -> Option<(i32, i32)> {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    let parts: Vec<&str> = text
        .split([',', ' ', 'x', '\t'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 2 {
        return None;
    }
    Some((parts[0].parse().ok()?, parts[1].parse().ok()?))
}

/// Parses a `zug://wm/...` deeplink.
///
/// Returns `None` when the text is not a `zug://wm/` link in
/// supported form (wrong scheme, empty path and no placement
/// params, or an unparsable param value). A bare
/// `zug://wm/<command-id>` has `spec == None`; a placement link
/// has `spec == Some(..)` (with the command id set when the path
/// names one, e.g. `zug://wm/place?...`).
#[derive(Clone, Debug, PartialEq)]
pub struct WmDeeplink {
    /// Catalogue command id from the path, if any.
    pub command_id: Option<String>,
    /// Placement spec from query params, if any.
    pub spec: Option<CustomSpec>,
}

/// Whether `text` is a `zug://wm/` deeplink.
pub fn is_wm_deeplink(text: &str) -> bool {
    text.trim().starts_with("zug://wm/")
}

/// Parses a `zug://wm/...` deeplink (see [`WmDeeplink`]).
pub fn parse_wm_deeplink(text: &str) -> Option<WmDeeplink> {
    let after_scheme = text.trim().strip_prefix("zug://wm/")?;
    let (path, query) = match after_scheme.split_once('?') {
        Some((path, query)) => (path, query),
        None => (after_scheme, ""),
    };
    let command_id = path.trim();
    let command_id = if command_id.is_empty() {
        None
    } else {
        Some(command_id.to_string())
    };
    if query.trim().is_empty() {
        return command_id.map(|id| WmDeeplink {
            command_id: Some(id),
            spec: None,
        });
    }
    let mut x = None;
    let mut y = None;
    let mut width = None;
    let mut height = None;
    for pair in query.split('&') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=')?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "x" => x = Some(Dimension::parse(value)?),
            "y" => y = Some(Dimension::parse(value)?),
            "w" | "width" => width = Some(Dimension::parse(value)?),
            "h" | "height" => height = Some(Dimension::parse(value)?),
            "pos" => {
                let (px, py) = parse_pair(value)?;
                x = Some(Dimension::Points(px));
                y = Some(Dimension::Points(py));
            }
            "size" => {
                let (pw, ph) = parse_pair(value)?;
                width = Some(Dimension::Points(pw));
                height = Some(Dimension::Points(ph));
            }
            _ => return None,
        }
    }
    if x.is_none() && y.is_none() && width.is_none() && height.is_none() {
        return command_id.map(|id| WmDeeplink {
            command_id: Some(id),
            spec: None,
        });
    }
    let spec = CustomSpec {
        x: x.unwrap_or(Dimension::Points(0)),
        y: y.unwrap_or(Dimension::Points(0)),
        width: width.unwrap_or(Dimension::Percent(100.0)),
        height: height.unwrap_or(Dimension::Percent(100.0)),
    };
    Some(WmDeeplink {
        command_id,
        spec: Some(spec),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorWorkArea {
        MonitorWorkArea::new(0, 0, 1920, 1040)
    }

    #[test]
    fn dimensions_parse_points_percent_and_negatives() {
        assert_eq!(Dimension::parse("100"), Some(Dimension::Points(100)));
        assert_eq!(Dimension::parse("-800"), Some(Dimension::Points(-800)));
        assert_eq!(Dimension::parse("50%"), Some(Dimension::Percent(50.0)));
        assert_eq!(Dimension::parse("-25%"), Some(Dimension::Percent(-25.0)));
        assert_eq!(Dimension::parse(""), None);
        assert_eq!(Dimension::parse("wide"), None);
        assert_eq!(Dimension::parse("%"), None);
        assert_eq!(Dimension::parse("nan%"), None, "non-finite rejected");
        assert_eq!(Dimension::parse("inf%"), None, "non-finite rejected");
    }

    #[test]
    fn positions_and_sizes_resolve_against_the_work_area() {
        let monitor = monitor();
        // Points are origin-relative (negative goes before it).
        assert_eq!(Dimension::Points(100).resolve_position(0, 1920), 100);
        assert_eq!(Dimension::Points(-100).resolve_position(0, 1920), -100);
        assert_eq!(Dimension::Points(-800).resolve_position(1920, 1440), 1120);
        // Percentages scale with the span.
        assert_eq!(
            Dimension::Percent(50.0).resolve_position(1920, 1440),
            1920 + 720
        );
        assert_eq!(Dimension::Percent(50.0).resolve_size(1920), 960);
        let rect = CustomSpec::centred_half().resolve(&monitor);
        assert_eq!(rect, WindowRect::new(480, 260, 960, 520));
        // Explicit points land verbatim (clamped sizes only).
        let spec = CustomSpec {
            x: Dimension::Points(100),
            y: Dimension::Points(100),
            width: Dimension::Points(800),
            height: Dimension::Points(600),
        };
        assert_eq!(spec.resolve(&monitor), WindowRect::new(100, 100, 800, 600));
        // Oversize resolves clamp to the work area.
        let huge = CustomSpec {
            x: Dimension::Points(0),
            y: Dimension::Points(0),
            width: Dimension::Percent(250.0),
            height: Dimension::Points(99999),
        };
        assert_eq!(huge.resolve(&monitor).width, 1920);
        assert_eq!(huge.resolve(&monitor).height, 1040);
    }

    #[test]
    fn pairs_parse_all_separator_spellings() {
        assert_eq!(parse_pair("100,100"), Some((100, 100)));
        assert_eq!(parse_pair("100 200"), Some((100, 200)));
        assert_eq!(parse_pair("100x200"), Some((100, 200)));
        assert_eq!(parse_pair("-800,-50"), Some((-800, -50)));
        assert_eq!(parse_pair("100"), None);
        assert_eq!(parse_pair(""), None);
        assert_eq!(parse_pair("a,b"), None);
    }

    #[test]
    fn deeplinks_parse_commands_places_and_shorthand() {
        assert!(is_wm_deeplink("zug://wm/left-half"));
        assert!(!is_wm_deeplink("https://example.com"));
        let command = parse_wm_deeplink("zug://wm/window-left-half").unwrap();
        assert_eq!(command.command_id.as_deref(), Some("window-left-half"));
        assert_eq!(command.spec, None);

        let place = parse_wm_deeplink("zug://wm/move?x=100&y=100&w=800&h=600").unwrap();
        assert_eq!(place.command_id.as_deref(), Some("move"));
        assert_eq!(
            place.spec.unwrap().resolve(&monitor()),
            WindowRect::new(100, 100, 800, 600)
        );
        let percent = parse_wm_deeplink("zug://wm/place?x=25%&y=25%&w=50%&h=50%").unwrap();
        assert_eq!(
            percent.spec.unwrap().resolve(&monitor()),
            WindowRect::new(480, 260, 960, 520)
        );
        let shorthand = parse_wm_deeplink("zug://wm/custom?pos=10,20&size=300,200").unwrap();
        assert_eq!(
            shorthand.spec.unwrap().resolve(&monitor()),
            WindowRect::new(10, 20, 300, 200)
        );
        // Partial placements default the missing axes.
        let partial = parse_wm_deeplink("zug://wm/move?x=100").unwrap();
        assert_eq!(partial.spec.unwrap().x, Dimension::Points(100));
        // Strict failures return None.
        assert_eq!(parse_wm_deeplink("zug://other"), None);
        assert_eq!(parse_wm_deeplink("zug://wm/"), None);
        assert_eq!(parse_wm_deeplink("zug://wm/move?bogus=1"), None);
        assert_eq!(parse_wm_deeplink("zug://wm/move?x=wide"), None);
    }
}
