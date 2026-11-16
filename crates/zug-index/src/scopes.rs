//! FILE-10 — Index scopes & removable drives.
//!
//! Scope toggles (network/removable), the keep-removed-volumes cache,
//! and the `GetLogicalDrives` / `GetDriveTypeW` / `WM_DEVICECHANGE`
//! surface. Every Win32 call is gated behind `skip_if_dry_run` —
//! lab never enumerates real drives.

/// Drive kind from `GetDriveTypeW`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Unknown,
    NoRoot,
    Removable,
    Fixed,
    Remote,
    CdRom,
    RamDisk,
}

impl DriveKind {
    /// Maps a `GetDriveTypeW` return code to [`DriveKind`].
    pub fn from_win32(code: u32) -> Self {
        match code {
            1 => Self::NoRoot,
            2 => Self::Removable,
            3 => Self::Fixed,
            4 => Self::Remote,
            5 => Self::CdRom,
            6 => Self::RamDisk,
            _ => Self::Unknown,
        }
    }

    /// Win32 return code for this kind.
    pub fn to_win32(self) -> u32 {
        match self {
            Self::Unknown => 0,
            Self::NoRoot => 1,
            Self::Removable => 2,
            Self::Fixed => 3,
            Self::Remote => 4,
            Self::CdRom => 5,
            Self::RamDisk => 6,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::NoRoot => "no-root",
            Self::Removable => "removable",
            Self::Fixed => "fixed",
            Self::Remote => "remote",
            Self::CdRom => "cdrom",
            Self::RamDisk => "ramdisk",
        }
    }

    /// Whether the drive is eligible for indexing by default.
    pub fn indexable_by_default(self) -> bool {
        matches!(self, Self::Fixed)
    }
}

/// One logical drive (`GetLogicalDrives` + `GetDriveTypeW`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeInfo {
    /// Drive letter without colon (`C`).
    pub letter: char,
    /// Drive kind.
    pub kind: DriveKind,
    /// Whether the drive currently answers (root accessible).
    pub available: bool,
    /// Volume label (from `GetDiskFreeSpaceEx` / registry; empty if unknown).
    pub label: String,
}

impl VolumeInfo {
    /// `C:` volume identifier.
    pub fn volume(&self) -> String {
        format!("{}:", self.letter)
    }
}

/// Parses a `GetLogicalDrives` bit mask into drive letters.
/// Bit 0 = `A:`, bit 25 = `Z:`.
pub fn parse_logical_drives(mask: u32) -> Vec<char> {
    let mut letters = Vec::new();
    for bit in 0..26u32 {
        if mask & (1u32 << bit) != 0 {
            letters.push((b'A' + (bit as u8)) as char);
        }
    }
    letters
}

/// Whether `volume` (e.g. `C:`) should be indexed under `scopes`.
pub fn volume_in_scope(scopes: &IndexScope, volume: &str, kind: DriveKind) -> bool {
    if scopes.roots.iter().any(|root| root == volume) {
        return true;
    }
    match kind {
        DriveKind::Fixed => true,
        DriveKind::Removable => scopes.include_removable,
        DriveKind::Remote => scopes.include_network,
        DriveKind::CdRom | DriveKind::RamDisk | DriveKind::Unknown | DriveKind::NoRoot => false,
    }
}

/// Index scopes & toggles (FILE-10 settings).
#[derive(Clone, Debug)]
pub struct IndexScope {
    /// Explicit roots to index (`C:\Users\dev`, `D:\Projects`).
    pub roots: Vec<String>,
    /// Whether network (remote) drives are indexed.
    pub include_network: bool,
    /// Whether removable drives are indexed.
    pub include_removable: bool,
    /// Whether files of removed volumes are kept (cached) or purged.
    pub keep_removed_volumes: bool,
    /// Directories that churn too much to watch (auto-excluded).
    pub auto_excluded_dirs: Vec<String>,
}

impl Default for IndexScope {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            include_network: false,
            include_removable: false,
            keep_removed_volumes: true,
            auto_excluded_dirs: vec![
                r"AppData\Local\Temp".to_owned(),
                "$Recycle.Bin".to_owned(),
                "node_modules".to_owned(),
                "target".to_owned(),
            ],
        }
    }
}

impl IndexScope {
    /// Fixed drives only (the safe default).
    pub fn fixed_only() -> Self {
        Self::default()
    }

    /// All drives including removable + network.
    pub fn all_drives() -> Self {
        Self {
            include_removable: true,
            include_network: true,
            ..Self::default()
        }
    }
}

/// `WM_DEVICECHANGE` notification (`WM_DEVICECHANGE` = `0x0219`).
pub const WM_DEVICECHANGE: u32 = 0x0219;
/// `DBT_DEVICEARRIVAL` (new volume appeared).
pub const DBT_DEVICEARRIVAL: u32 = 0x8000;
/// `DBT_DEVICEREMOVECOMPLETE` (volume removed).
pub const DBT_DEVICEREMOVECOMPLETE: u32 = 0x8004;
/// `DBT_VOLUMEREMOVED` (volume removed, older).
pub const DBT_VOLUMEREMOVED: u32 = 0x8001;

/// A device-change event (`WM_DEVICECHANGE` wParam + lParam volume).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceChange {
    /// `DBT_DEVICEARRIVAL`: `letter` became available.
    Arrived { letter: char },
    /// `DBT_DEVICEREMOVECOMPLETE` / `DBT_VOLUMEREMOVED`.
    Removed { letter: char },
    /// Any other device change (ignored).
    Other,
}

/// Parses a `WM_DEVICECHANGE` message into a [`DeviceChange`].
/// `w_param` is the DBT constant; `l_param` is a `DEV_BROADCAST_HDR`
/// whose `dbch_deviceType` is 2 (volume) and whose `dbch_data`
/// starts with the drive unit mask (bit 0 = `A:`).
pub fn parse_device_change(w_param: u32, l_param_units: u32) -> DeviceChange {
    match w_param {
        DBT_DEVICEARRIVAL => {
            // Lowest set unit bit names the arrived volume.
            if l_param_units == 0 {
                DeviceChange::Other
            } else {
                let bit = l_param_units.trailing_zeros() as u8;
                if bit >= 26 {
                    DeviceChange::Other
                } else {
                    DeviceChange::Arrived {
                        letter: (b'A' + bit) as char,
                    }
                }
            }
        }
        DBT_DEVICEREMOVECOMPLETE | DBT_VOLUMEREMOVED => {
            if l_param_units == 0 {
                DeviceChange::Other
            } else {
                let bit = l_param_units.trailing_zeros() as u8;
                if bit >= 26 {
                    DeviceChange::Other
                } else {
                    DeviceChange::Removed {
                        letter: (b'A' + bit) as char,
                    }
                }
            }
        }
        _ => DeviceChange::Other,
    }
}

/// Enumerates logical drives (`GetLogicalDrives` + `GetDriveTypeW`).
/// Dry-run gated: lab returns the fixture volumes, never real drives.
pub fn enumerate_volumes() -> Vec<VolumeInfo> {
    if zug_platform::skip_if_dry_run(
        "GetLogicalDrives",
        "return=bitmask; classify=GetDriveTypeW per drive",
    ) {
        // Lab fixture: C: fixed + D: fixed + E: removable.
        return vec![
            VolumeInfo {
                letter: 'C',
                kind: DriveKind::Fixed,
                available: true,
                label: "System".to_owned(),
            },
            VolumeInfo {
                letter: 'D',
                kind: DriveKind::Fixed,
                available: true,
                label: "Data".to_owned(),
            },
            VolumeInfo {
                letter: 'E',
                kind: DriveKind::Removable,
                available: true,
                label: "USB".to_owned(),
            },
        ];
    }
    #[cfg(windows)]
    {
        enumerate_volumes_windows()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn enumerate_volumes_windows() -> Vec<VolumeInfo> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = unsafe { GetLogicalDrives() };
    parse_logical_drives(mask)
        .into_iter()
        .map(|letter| {
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
            let kind = unsafe {
                DriveKind::from_win32(GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())))
            };
            VolumeInfo {
                letter,
                kind,
                available: kind != DriveKind::NoRoot && kind != DriveKind::Unknown,
                label: String::new(),
            }
        })
        .collect()
}

/// Whether `path` is under an auto-excluded churn directory.
pub fn is_auto_excluded(scopes: &IndexScope, path: &str) -> bool {
    let normalized = path.to_ascii_lowercase().replace('/', "\\");
    scopes.auto_excluded_dirs.iter().any(|excluded| {
        let needle = excluded.to_ascii_lowercase().replace('/', "\\");
        if needle.contains('\\') {
            normalized.contains(&needle)
        } else {
            normalized.split('\\').any(|segment| segment == needle)
        }
    })
}

/// Applies a [`DeviceChange`] to the known volumes: arrivals add a
/// fixed volume, removals mark it unavailable (or drop it when the
/// scope purges removed volumes).
pub fn apply_device_change(
    volumes: &mut Vec<VolumeInfo>,
    change: DeviceChange,
    scopes: &IndexScope,
) {
    match change {
        DeviceChange::Arrived { letter } => {
            if !volumes.iter().any(|v| v.letter == letter) {
                volumes.push(VolumeInfo {
                    letter,
                    kind: DriveKind::Fixed,
                    available: true,
                    label: String::new(),
                });
            } else if let Some(volume) = volumes.iter_mut().find(|v| v.letter == letter) {
                volume.available = true;
            }
        }
        DeviceChange::Removed { letter } => {
            if scopes.keep_removed_volumes {
                if let Some(volume) = volumes.iter_mut().find(|v| v.letter == letter) {
                    volume.available = false;
                }
                // Keep-removed-volumes cache: the volume row stays so
                // its indexed files remain searchable.
            } else {
                volumes.retain(|v| v.letter != letter);
            }
        }
        DeviceChange::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_kinds_map_from_win32_codes() {
        assert_eq!(DriveKind::from_win32(3), DriveKind::Fixed);
        assert_eq!(DriveKind::from_win32(2), DriveKind::Removable);
        assert_eq!(DriveKind::from_win32(4), DriveKind::Remote);
        assert_eq!(DriveKind::from_win32(5), DriveKind::CdRom);
        assert_eq!(DriveKind::from_win32(6), DriveKind::RamDisk);
        assert_eq!(DriveKind::from_win32(99), DriveKind::Unknown);
        assert_eq!(DriveKind::Fixed.to_win32(), 3);
    }

    #[test]
    fn logical_drive_masks_parse_to_letters() {
        assert_eq!(parse_logical_drives(0b0000_0100), vec!['C']);
        assert_eq!(parse_logical_drives((1 << 0) | (1 << 25)), vec!['A', 'Z']);
        assert!(parse_logical_drives(0).is_empty());
        assert_eq!(parse_logical_drives((1 << 3) | (1 << 4)), vec!['D', 'E']);
    }

    #[test]
    fn scope_toggles_gate_network_and_removable() {
        let fixed = IndexScope::fixed_only();
        assert!(volume_in_scope(&fixed, "C:", DriveKind::Fixed));
        assert!(!volume_in_scope(&fixed, "E:", DriveKind::Removable));
        assert!(!volume_in_scope(&fixed, "N:", DriveKind::Remote));
        assert!(!volume_in_scope(&fixed, "F:", DriveKind::CdRom));

        let all = IndexScope::all_drives();
        assert!(volume_in_scope(&all, "E:", DriveKind::Removable));
        assert!(volume_in_scope(&all, "N:", DriveKind::Remote));

        let scoped = IndexScope {
            roots: vec!["F:".to_owned()],
            ..IndexScope::fixed_only()
        };
        assert!(volume_in_scope(&scoped, "F:", DriveKind::CdRom));
    }

    #[test]
    fn device_change_arrival_and_removal() {
        let scopes = IndexScope::fixed_only();
        let mut volumes = vec![VolumeInfo {
            letter: 'C',
            kind: DriveKind::Fixed,
            available: true,
            label: String::new(),
        }];
        // Arrival of D: (bit 3).
        let change = parse_device_change(DBT_DEVICEARRIVAL, 1 << 3);
        assert_eq!(change, DeviceChange::Arrived { letter: 'D' });
        apply_device_change(&mut volumes, change, &scopes);
        assert_eq!(volumes.len(), 2);
        assert!(volumes.iter().any(|v| v.letter == 'D' && v.available));

        // Removal keeps the row when keep-removed-volumes is on.
        let removed = parse_device_change(DBT_DEVICEREMOVECOMPLETE, 1 << 3);
        assert_eq!(removed, DeviceChange::Removed { letter: 'D' });
        apply_device_change(&mut volumes, removed, &scopes);
        assert_eq!(volumes.len(), 2);
        assert!(
            !volumes
                .iter()
                .find(|v| v.letter == 'D')
                .expect("D")
                .available
        );

        // ...and purges it when off.
        let purge = IndexScope {
            keep_removed_volumes: false,
            ..IndexScope::fixed_only()
        };
        apply_device_change(&mut volumes, DeviceChange::Removed { letter: 'C' }, &purge);
        assert!(!volumes.iter().any(|v| v.letter == 'C'));

        assert_eq!(parse_device_change(0x9999, 0), DeviceChange::Other);
        assert_eq!(
            parse_device_change(DBT_DEVICEARRIVAL, 0),
            DeviceChange::Other
        );
    }

    #[test]
    fn auto_excluded_churn_dirs_match_segments() {
        let scopes = IndexScope::default();
        assert!(is_auto_excluded(
            &scopes,
            r"C:\Users\dev\AppData\Local\Temp\scratch.txt"
        ));
        assert!(is_auto_excluded(
            &scopes,
            r"C:\Projects\zug\target\debug\a.bin"
        ));
        assert!(is_auto_excluded(
            &scopes,
            r"C:\Projects\web\node_modules\a.js"
        ));
        assert!(!is_auto_excluded(
            &scopes,
            r"C:\Users\dev\Documents\notes.md"
        ));
    }

    #[test]
    fn enumerate_volumes_is_dry_run_gated_and_returns_fixture_drives() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let volumes = enumerate_volumes();
        // Fixture drives: C + D fixed, E removable.
        assert_eq!(volumes.len(), 3);
        assert!(volumes
            .iter()
            .any(|v| v.letter == 'C' && v.kind == DriveKind::Fixed));
        assert!(volumes
            .iter()
            .any(|v| v.letter == 'E' && v.kind == DriveKind::Removable));
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "GetLogicalDrives"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
