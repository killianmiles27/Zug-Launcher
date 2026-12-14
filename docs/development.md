# Build and test on Windows

Use Windows 11 x64, stable Rust with the MSVC toolchain, Visual Studio C++ build tools and a Windows SDK. Run commands from the repository root in PowerShell.

```powershell
cargo build --locked --release -p zug-app
```

The launcher binary is `target\release\zug.exe`. For an installer with the companion indexer, run the packaging script.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

The script takes the version from the workspace manifest and writes the installer, portable archive, launcher and checksums to `dist\`.

## Test without taking over Alt+Space

```powershell
# Tests set their own dry-run flags and mock system calls.
# The test harness assigns each lab instance an isolated name.
$env:RUST_TEST_THREADS = "1"
cargo xtask check
cargo xtask perf
$env:ZUG_THEME = "dark"
cargo xtask lab --filter core-08
$env:ZUG_THEME = "light"
cargo xtask lab --filter core-08
```

Use a dedicated shell for these variables. Lab mode uses fixtures, disables global hooks and records side effects. Open the reported contact sheet under `target\lab` to compare the two themes. Lab checks do not exercise live Windows hooks or installer behavior.

## Code map

- [zug-app](../crates/zug-app/src) owns the GPUI window, settings and desktop command routing.
- [zug-ui](../crates/zug-ui/src) loads the [design tokens](spec/design-tokens.toml).
- [zug-search](../crates/zug-search/src) ranks results. See the [ranking cases](../tests/ranking.toml).
- [zug-platform](../crates/zug-platform/src) wraps Windows APIs and dry-run behavior.
- [zug-lab](../crates/zug-lab/src) and [xtask](../xtask/src) drive verification.

Run `cargo xtask spec check` after changing specifications. Regenerate the [feature index](spec/INDEX.md) with `cargo xtask spec index`.
