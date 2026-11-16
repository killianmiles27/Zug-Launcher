//! Shell-link target parsing and guarded Windows resolution.
use std::path::Path;

fn u16_at(b: &[u8], p: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], p: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?) as usize)
}
fn ansi(b: &[u8], p: usize, end: usize) -> Option<String> {
    let s = b.get(p..end)?;
    let n = s.iter().position(|x| *x == 0)?;
    Some(String::from_utf8_lossy(&s[..n]).into_owned())
}
fn wide(b: &[u8], p: usize, end: usize) -> Option<String> {
    let s = b.get(p..end)?;
    let mut v = Vec::new();
    for c in s.as_chunks::<2>().0 {
        let c = u16::from_le_bytes([c[0], c[1]]);
        if c == 0 {
            return String::from_utf16(&v).ok();
        }
        v.push(c);
    }
    None
}
/// Parse a local target from a Shell Link LinkInfo structure; malformed or
/// unsupported links return None without accessing the filesystem.
pub fn parse_target(bytes: &[u8]) -> Option<String> {
    const CLSID: [u8; 16] = [1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
    if u32_at(bytes, 0)? != 0x4c || bytes.get(4..20)? != CLSID {
        return None;
    }
    let flags = u32_at(bytes, 20)?;
    let mut p: usize = 0x4c;
    if flags & 1 != 0 {
        p = p.checked_add(2 + u16_at(bytes, p)?)?;
    }
    if flags & 2 == 0 {
        return None;
    }
    let size = u32_at(bytes, p)?;
    let end = p.checked_add(size)?;
    if end > bytes.len() || size < 0x1c {
        return None;
    }
    let header = u32_at(bytes, p + 4)?;
    let base = u32_at(bytes, p + 16)?;
    let suffix = u32_at(bytes, p + 24)?;
    let ub = if header >= 0x24 {
        u32_at(bytes, p + 28)?
    } else {
        0
    };
    let us = if header >= 0x24 {
        u32_at(bytes, p + 32)?
    } else {
        0
    };
    let base = if ub != 0 {
        wide(bytes, p.checked_add(ub)?, end)?
    } else if base != 0 {
        ansi(bytes, p.checked_add(base)?, end)?
    } else {
        return None;
    };
    let suffix = if us != 0 {
        wide(bytes, p.checked_add(us)?, end).unwrap_or_default()
    } else if suffix != 0 {
        ansi(bytes, p.checked_add(suffix)?, end).unwrap_or_default()
    } else {
        String::new()
    };
    if suffix.is_empty() || base.to_lowercase().ends_with(&suffix.to_lowercase()) {
        Some(base)
    } else {
        Some(format!(
            "{}\\{}",
            base.trim_end_matches('\\'),
            suffix.trim_start_matches('\\')
        ))
    }
}

/// Resolve a link with the shell, suppressed in lab/dry-run mode.
pub fn resolve(path: &Path) -> Option<String> {
    if zug_platform::skip_if_dry_run("IShellLinkW", path.display().to_string()) {
        return None;
    }
    resolve_native(path)
}
#[cfg(not(windows))]
fn resolve_native(_: &Path) -> Option<String> {
    None
}
#[cfg(windows)]
fn resolve_native(path: &Path) -> Option<String> {
    use windows::{
        core::{Interface, HSTRING},
        Win32::{
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
            },
            UI::Shell::{IShellLinkW, ShellLink},
        },
    };
    // COM objects and initialization are kept on this thread and released before uninitialization.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            persist
                .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
                .ok()?;
            let mut buf = [0u16; 32768];
            link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let len = buf.iter().position(|c| *c == 0)?;
            (len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
        })();
        if initialized {
            CoUninitialize();
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_truncated_and_invalid_links() {
        for n in 0..100 {
            assert_eq!(parse_target(&vec![0; n]), None);
        }
    }
    #[test]
    fn parses_local_link() {
        let mut b = vec![0u8; 0x4c + 0x40];
        b[0] = 0x4c;
        b[4..20].copy_from_slice(&[1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
        b[20] = 2;
        b[0x4c] = 0x40;
        b[0x50] = 0x1c;
        b[0x5c] = 0x1c;
        b[0x64] = 0x2d;
        b[0x68..0x78].copy_from_slice(b"C:\\Apps\\edit.exe");
        b[0x79..0x81].copy_from_slice(b"edit.exe");
        assert_eq!(parse_target(&b).as_deref(), Some("C:\\Apps\\edit.exe"));
    }
}
