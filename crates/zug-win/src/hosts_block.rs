//! Marker-scoped focus site block staging. Real system hosts files are never written.
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

pub const BEGIN: &str = "# >>> ZUG-FOCUS-BEGIN";
pub const END: &str = "# <<< ZUG-FOCUS-END";

/// Render validated ASCII DNS names in deterministic order.
pub fn render_hosts_section(domains: &[String]) -> io::Result<String> {
    let mut names = BTreeSet::new();
    for domain in domains {
        let name = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if name.len() > 253
            || name.is_empty()
            || !name.contains('.')
            || name.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid domain",
            ));
        }
        names.insert(name);
    }
    let mut section = format!("{BEGIN}\n");
    for name in names {
        section.push_str(&format!("0.0.0.0 {name}\n:: {name}\n"));
    }
    section.push_str(END);
    section.push('\n');
    Ok(section)
}

/// Remove exactly one well-formed marker section, preserving all other bytes.
pub fn strip_hosts_section(input: &str) -> io::Result<String> {
    let mut start = None;
    let mut end = None;
    let mut offset = 0;
    for line in input.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        if text == BEGIN {
            if start.is_some() || end.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "duplicate hosts marker",
                ));
            }
            start = Some(offset);
        } else if text == END {
            if start.is_none() || end.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unmatched hosts marker",
                ));
            }
            end = Some(offset + line.len());
        }
        offset += line.len();
    }
    match (start, end) {
        (None, None) => Ok(input.to_owned()),
        (Some(a), Some(b)) => Ok(format!("{}{}", &input[..a], &input[b..])),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unmatched hosts marker",
        )),
    }
}

/// Replace the section, or append it if absent.
pub fn upsert_hosts_section(input: &str, domains: &[String]) -> io::Result<String> {
    let section = render_hosts_section(domains)?;
    let clean = strip_hosts_section(input)?;
    if let Some(start) = input
        .split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let current = *offset;
            *offset += line.len();
            Some((current, line.trim_end_matches(['\r', '\n'])))
        })
        .find_map(|(offset, line)| (line == BEGIN).then_some(offset))
    {
        return Ok(format!("{}{}{}", &clean[..start], section, &clean[start..]));
    }
    let mut output = clean;
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(&section);
    Ok(output)
}

/// The explicitly configured staging file, or a temporary staging file.
pub fn hosts_target_path() -> PathBuf {
    std::env::var_os("ZUG_FOCUS_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("zug-focus-hosts"))
}

// Restrict writes to the canonical temporary directory. This also rejects links
// and aliases to the system hosts file, regardless of system root configuration.
fn checked_target(path: &Path) -> io::Result<PathBuf> {
    let temp = std::fs::canonicalize(std::env::temp_dir())?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = std::fs::canonicalize(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing staging filename"))?;
    let target = parent.join(name);
    if !parent.starts_with(temp)
        || std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "hosts staging target must be a regular file in the temporary directory",
        ));
    }
    Ok(target)
}

fn update(path: &Path, domains: Option<&[String]>) -> io::Result<()> {
    let path = checked_target(path)?;
    if zug_platform::skip_if_dry_run("FocusHostsWrite", format!("path={}", path.display())) {
        return Ok(());
    }
    let old = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let new = match domains {
        Some(d) => upsert_hosts_section(&old, d)?,
        None => strip_hosts_section(&old)?,
    };
    std::fs::write(&path, new)?;
    zug_platform::applied().record("FocusHostsWrite", format!("path={}", path.display()));
    Ok(())
}

/// Stage a block at the configured temporary target.
pub fn apply_hosts_block(domains: &[String]) -> io::Result<()> {
    update(&hosts_target_path(), Some(domains))
}
/// Remove the staged block at the configured temporary target.
pub fn clear_hosts_block() -> io::Result<()> {
    update(&hosts_target_path(), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendering_validates_and_deduplicates() {
        let domains = vec![" Example.COM. ".into(), "example.com".into()];
        assert_eq!(
            render_hosts_section(&domains).unwrap(),
            format!("{BEGIN}\n0.0.0.0 example.com\n:: example.com\n{END}\n")
        );
        for bad in [
            "evil.com\n127.0.0.1 x",
            "-bad.com",
            "a..com",
            "a.com #foo",
            "localhost",
        ] {
            assert!(render_hosts_section(&[bad.into()]).is_err());
        }
    }
    #[test]
    fn transforms_are_idempotent_and_reject_broken_markers() {
        let domains = vec!["example.com".into()];
        let first = upsert_hosts_section("127.0.0.1 localhost\n", &domains).unwrap();
        assert_eq!(upsert_hosts_section(&first, &domains).unwrap(), first);
        assert_eq!(
            strip_hosts_section(&first).unwrap(),
            "127.0.0.1 localhost\n"
        );
        assert!(strip_hosts_section(BEGIN).is_err());
        assert!(strip_hosts_section(&format!("{BEGIN}\n{END}\n{BEGIN}\n{END}\n")).is_err());
    }
    #[test]
    fn staging_is_dry_run_gated() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "zug-hosts-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts");
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        update(&path, Some(&["example.com".into()])).unwrap();
        assert!(!path.exists());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "FocusHostsWrite"));
        zug_platform::set_lab_mode(false);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
