//! Embeds `zug.exe.manifest` into the binary without a resource compiler.
//!
//! `gpui`'s Windows backend imports `comctl32!TaskDialogIndirect`, which only
//! exists in the Common-Controls v6 side-by-side assembly. The default manifest
//! binds classic comctl32 5.82, so the process died with
//! `STATUS_ENTRYPOINT_NOT_FOUND` before `main`. MSVC's linker can merge and
//! embed a manifest itself (`/MANIFEST:EMBED` + `/MANIFESTINPUT`), which keeps
//! the build free of rc.exe / Windows SDK dependencies.

fn main() {
    println!("cargo:rerun-if-changed=zug.exe.manifest");

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("zug.exe.manifest");
    // Only the MSVC linker understands these; on any other host toolchain the
    // manifest step is skipped instead of failing the build.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
        // Keep the embedded manifest as-is rather than merging extra UAC/version
        // data, so the Common-Controls dependency always survives the merge.
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    }
}
