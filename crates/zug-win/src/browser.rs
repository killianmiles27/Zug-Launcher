//! Offline Chromium data readers and native messaging framing.
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::Path;
use zug_search::{ItemKind, SearchItem};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserEntry {
    pub title: String,
    pub url: String,
}

/// Traverse all bookmark roots, including nested folders.
pub fn bookmarks(json: &str) -> Result<Vec<BrowserEntry>, serde_json::Error> {
    fn walk(value: &serde_json::Value, out: &mut Vec<BrowserEntry>) {
        match value {
            serde_json::Value::Object(map) => {
                if map.get("type").and_then(|v| v.as_str()) == Some("url") {
                    if let Some(url) = map.get("url").and_then(|v| v.as_str()) {
                        out.push(BrowserEntry {
                            title: map
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_owned(),
                            url: url.to_owned(),
                        });
                    }
                } else {
                    for value in map.values() {
                        walk(value, out);
                    }
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    walk(value, out);
                }
            }
            _ => {}
        }
    }
    let value = serde_json::from_str(json)?;
    let mut out = Vec::new();
    walk(&value, &mut out);
    Ok(out)
}

/// Read a caller-supplied snapshot of Chromium's History database.
pub fn history_snapshot(path: &Path, limit: u32) -> rusqlite::Result<Vec<BrowserEntry>> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt =
        db.prepare("SELECT title, url FROM urls ORDER BY last_visit_time DESC LIMIT ?1")?;
    let rows = stmt.query_map([limit], |row| {
        Ok(BrowserEntry {
            title: row.get(0)?,
            url: row.get(1)?,
        })
    })?;
    rows.collect()
}

/// Native messaging frames use a 32-bit native-endian byte count and UTF-8 JSON.
pub fn read_message(reader: &mut impl Read) -> io::Result<serde_json::Value> {
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    let len = u32::from_ne_bytes(header) as usize;
    if len > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native message too large",
        ));
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
pub fn write_message(writer: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native message too large",
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_ne_bytes())?;
    writer.write_all(&bytes)
}
pub fn manifest(executable: &Path, extension_id: &str) -> serde_json::Value {
    serde_json::json!({"name":"com.zug.browser", "description":"Zug browser integration", "path":executable, "type":"stdio", "allowed_origins":[format!("chrome-extension://{extension_id}/")]})
}
pub fn resolve_tab(template: &str, active: &BrowserEntry) -> String {
    template.replace("{browser-tab}", &active.url)
}
pub fn catalog() -> Vec<SearchItem> {
    [
        (
            "browser-tabs",
            "Search Browser Tabs",
            vec!["tabs", "browser", "{browser-tab}"],
        ),
        (
            "browser-bookmarks",
            "Search Browser Bookmarks",
            vec!["bookmarks", "browser"],
        ),
        (
            "browser-history",
            "Search Browser History",
            vec!["history", "browser"],
        ),
    ]
    .into_iter()
    .map(|(id, title, words)| {
        SearchItem::new(id, title, ItemKind::Command).keywords(words.into_iter().map(str::to_owned))
    })
    .collect()
}
/// Copy a live History database and its WAL files into a private temporary directory.
/// The directory guard removes every copy even if opening or querying fails.
pub fn read_history(
    path: &Path,
    limit: u32,
) -> Result<Vec<BrowserEntry>, Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Snapshot(std::path::PathBuf);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!(
        "zug-history-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir)?;
    let guard = Snapshot(dir);
    let dest = guard.0.join("History");
    std::fs::copy(path, &dest)?;
    for suffix in ["-wal", "-shm"] {
        let mut source = path.as_os_str().to_os_string();
        source.push(suffix);
        let mut target = dest.as_os_str().to_os_string();
        target.push(suffix);
        match std::fs::copy(source, target) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(history_snapshot(&dest, limit)?)
}

/// Registry registration is intentionally restricted to the lab registry namespace.
pub fn register_native_host(browser: &str, manifest_path: &Path) -> io::Result<()> {
    let vendor = match browser {
        "chrome" => "Google\\Chrome",
        "edge" => "Microsoft\\Edge",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported browser",
            ))
        }
    };
    let subkey = format!("Software\\ZugLab\\{vendor}\\NativeMessagingHosts\\com.zug.browser");
    let value: Vec<u8> = manifest_path
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    zug_platform::write_registry_hkcu(&subkey, "", 1, &value)
}

/// Files for an MV3 extension. The host receives complete tab snapshots.
pub fn extension_manifest() -> serde_json::Value {
    serde_json::json!({"manifest_version":3,"name":"Zug Browser Bridge","version":"1.0.0","permissions":["tabs","nativeMessaging"],"background":{"service_worker":"background.js"}})
}
pub const EXTENSION_BACKGROUND: &str = r#"const port = chrome.runtime.connectNative('com.zug.browser');
async function sync() { const tabs = await chrome.tabs.query({}); port.postMessage({type:'tabs', tabs:tabs.map(t => ({id:t.id, title:t.title || '', url:t.url || '', active:t.active, windowId:t.windowId}))}); }
chrome.tabs.onCreated.addListener(sync); chrome.tabs.onUpdated.addListener(sync); chrome.tabs.onRemoved.addListener(sync); chrome.tabs.onActivated.addListener(sync); chrome.windows.onFocusChanged.addListener(sync); sync();"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_nested_bookmarks_and_frames() {
        let entries = bookmarks(r#"{"roots":{"bar":{"children":[{"type":"url","name":"Example","url":"https://example.com"}]}}}"#).unwrap();
        assert_eq!(
            resolve_tab("go {browser-tab}", &entries[0]),
            "go https://example.com"
        );
        let value = serde_json::json!({"tabs":entries});
        let mut bytes = Vec::new();
        write_message(&mut bytes, &value).unwrap();
        assert_eq!(read_message(&mut bytes.as_slice()).unwrap(), value);
        assert!(read_message(&mut (u32::MAX.to_ne_bytes()).as_slice()).is_err());
    }
    #[test]
    fn reads_history_database() {
        let path = std::env::temp_dir().join(format!("zug-history-{}.sqlite", std::process::id()));
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE urls(title TEXT, url TEXT, last_visit_time INTEGER); INSERT INTO urls VALUES('Example','https://example.com',1);").unwrap();
        drop(db);
        assert_eq!(history_snapshot(&path, 1).unwrap()[0].title, "Example");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn snapshot_copy_mv3_manifest_and_lab_registry_are_safe() {
        // The crate-wide lock (`crate::run::RUN_SWITCH`) serializes every
        // test that clears the dry-run log or flips process-wide lab mode;
        // without it this test races the auto-quit/focus-session clears and
        // loses the `NativeMessagingHosts` entry it asserts on.
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();

        let db_path =
            std::env::temp_dir().join(format!("zug-live-history-{}.sqlite", std::process::id()));
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE urls(title TEXT, url TEXT, last_visit_time INTEGER); INSERT INTO urls VALUES('Zug','https://zug.dev',42);").unwrap();
        drop(db);
        let rows = read_history(&db_path, 5).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Zug");
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));

        let ext = extension_manifest();
        assert_eq!(ext["manifest_version"], 3);
        assert!(EXTENSION_BACKGROUND.contains("connectNative"));
        let host = manifest(Path::new("C:\\Zug\\host.exe"), "abcdef");
        assert_eq!(host["type"], "stdio");

        assert!(register_native_host("chrome", Path::new("C:\\Zug\\host.json")).is_ok());
        assert!(register_native_host("unknown", Path::new("C:\\Zug\\host.json")).is_err());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.detail.contains("NativeMessagingHosts") && e.detail.contains("ZugLab")));
        assert_eq!(catalog().len(), 3);

        zug_platform::log().clear();
        zug_platform::set_lab_mode(prev);
    }
}
