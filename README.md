<div align="center">

<img src="assets/zug-app-icon.svg" width="96" alt="Zug Launcher" />

# Zug Launcher

A calm, native launcher for Windows 11. One window, one hotkey, everything
at your fingertips — written in Rust on GPUI, with a dark-blue liquid-glass
look, instant fuzzy search, and AI that runs on your own API keys (BYOK).

</div>

## Features

- **Instant fuzzy search** across apps, files, windows, and commands
- **Quick AI** — press `Tab` to ask your own AI provider inline (BYOK)
- **Window management** — move, resize, and snap windows without the mouse
- **Clipboard history**, **snippets**, **file search**, **calculator**,
  and quick **system actions**

## Install

1. Download **`Zug-Setup-v0.3.0-win64.exe`** from GitHub Releases.
2. Double-click it. No administrator rights are needed — Zug installs per
   user, the same way VS Code and Raycast do.
3. Optional: choose **"Start Zug automatically when Windows starts?"**
   (you can change this anytime in Zug Settings).
4. Zug lives in the Windows System Tray. Press **`Alt+Space`** anywhere to
   launch it.

## Keyboard shortcuts

| Key               | Action                          |
| ----------------- | ------------------------------- |
| `Alt+Space`       | Launch Zug                    |
| `Tab`             | Quick AI                        |
| `Ctrl+K`          | Action panel                    |
| `Ctrl+,`          | Settings                        |
| `Esc`             | Back / close                    |

## Build from source

Requires Rust (stable) on Windows 11.

```powershell
cargo build --release -p zug-app
```

The binary is produced at `target\release\zug.exe`.

To produce the release installer and portable zip, run:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

Artifacts are written to `dist\` (`Zug-Setup-v0.3.0-win64.exe`,
`Zug-v0.3.0-win64-portable.zip`, and `SHA256SUMS.txt`).

## License

MIT. See `LICENSE` if present in the release archive.
