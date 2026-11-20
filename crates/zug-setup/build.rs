//! Build script for `zug-setup.exe`.
//!
//! * **Application icon** — embeds `assets/zug.ico` into the installer
//!   itself (identical pure-Rust `.res` approach as `crates/zug-app/build.rs`)
//!   so the setup executable carries the real Zug logo.
//! * **Embedded payload** — when `ZUG_SETUP_PAYLOAD` points at a payload zip
//!   (set by `scripts/build-release.ps1`), emits the `has_embedded_payload`
//!   cfg and the payload path as a compile-time env var so `main.rs` can
//!   `include_bytes!` it. When unset (normal `cargo check`/`cargo test`),
//!   the crate compiles cleanly with an empty fallback payload.

use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("zug.ico");

    println!("cargo:rerun-if-changed={}", ico_path.display());
    println!("cargo:rerun-if-env-changed=ZUG_SETUP_PAYLOAD");
    // Declared unconditionally so dev builds (no payload) do not warn about
    // the unexpected `has_embedded_payload` cfg.
    println!("cargo::rustc-check-cfg=cfg(has_embedded_payload)");

    if let Ok(payload) = std::env::var("ZUG_SETUP_PAYLOAD") {
        let payload = payload.trim();
        if !payload.is_empty() {
            println!("cargo:rustc-cfg=has_embedded_payload");
            println!("cargo:rustc-env=ZUG_SETUP_PAYLOAD_PATH={payload}");
            println!("cargo:rerun-if-changed={payload}");
        }
    }

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    if let Ok(ico_bytes) = std::fs::read(&ico_path) {
        if let Some(res_bytes) = build_icon_res(&ico_bytes) {
            let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR set"));
            let res_path = out_dir.join("zug-setup-icon.res");
            if write_if_changed(&res_path, &res_bytes).is_ok() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
        }
    }
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    std::fs::write(path, bytes)
}

/// Converts a standard `.ico` file into a 32-bit Win32 `.res` binary file
/// containing `RT_ICON` entries (IDs 1..=N) and `RT_GROUP_ICON` (ID 1).
fn build_icon_res(ico: &[u8]) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }

    let mut out = Vec::with_capacity(ico.len() + 512);
    // Standard 32-bit .res empty header record (32 bytes).
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, // DataSize = 0
        0x20, 0x00, 0x00, 0x00, // HeaderSize = 32
        0xFF, 0xFF, 0x00, 0x00, // Type = 0
        0xFF, 0xFF, 0x00, 0x00, // Name = 0
        0x00, 0x00, 0x00, 0x00, // DataVersion
        0x00, 0x00, // MemoryFlags
        0x00, 0x00, // LanguageId
        0x00, 0x00, 0x00, 0x00, // Version
        0x00, 0x00, 0x00, 0x00, // Characteristics
    ]);

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let base = 6 + i * 16;
        let size =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        if offset.checked_add(size)? > ico.len() {
            return None;
        }
        let icon_id = (i + 1) as u16;
        // GRPICONDIRENTRY: first 12 bytes of ICONDIRENTRY + 2-byte resource ID.
        group.extend_from_slice(&ico[base..base + 12]);
        group.extend_from_slice(&icon_id.to_le_bytes());

        // RT_ICON = 3
        push_res_record(&mut out, 3, icon_id, &ico[offset..offset + size]);
    }

    // RT_GROUP_ICON = 14, ID = 1 (primary executable icon)
    push_res_record(&mut out, 14, 1, &group);
    Some(out)
}

fn push_res_record(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let data_size = data.len() as u32;
    let header_size: u32 = 32;
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags (MOVEABLE | PURE | DISCARDABLE)
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
