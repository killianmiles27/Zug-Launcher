# Zug Launcher

Press **Alt+Space**, type part of an app name, and hit **Enter**. Zug is a keyboard launcher for Windows 11 that also searches files, switches windows, does quick calculations and runs commands like **Toggle HDR**.

[Download for Windows x64](https://github.com/killianmiles27/Zug-Launcher/releases/latest) · [User guide](docs/guide.md) · [Privacy and local data](docs/privacy.md) · [Release notes](CHANGELOG.md)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/launcher-light.png">
  <img src="docs/images/launcher-dark.png" width="750" alt="Zug showing file search, app search and other commands with keyboard shortcuts">
</picture>

## Install

Choose one download from the [latest release](https://github.com/killianmiles27/Zug-Launcher/releases/latest).

| Download | How to use it |
| --- | --- |
| `Zug-Setup-…-win64.exe` | Run the installer for your Windows account. Choose whether Zug should start at login. |
| `Zug-…-win64-portable.zip` | Extract the whole archive into a writable folder and run `zug.exe`. Settings and history still use your Windows profile. |

The builds are unsigned. [Verify the SHA-256 checksum](docs/guide.md#verify-a-download) before running a download. The separate `zug.exe` is for the updater.

## Try it

- Type `12 * 8` and press **Enter** to copy the answer.
- Search for **Switch Windows** to jump to an open window.
- Select a result and press **Ctrl+K** to see its other actions.
- Press **Ctrl+,** to open Settings. **Esc** goes back or hides the launcher.

**Clipboard history is off by default as of v0.5.0**, including after an upgrade. To save copied items, enable **Settings → General → Save clipboard history**, then quit and reopen Zug. Turning it off leaves saved items on disk.

Quick AI is optional. **Tab** opens it from search. Requests go to the provider you configure and may incur charges. You can use the launcher without an AI account.

## Help and development

If the shortcut is already taken, open Zug from the system tray and [change the hotkey](docs/guide.md#the-shortcut-does-nothing). Use **Check for Updates** in the tray menu for new versions.

[Report a bug](https://github.com/killianmiles27/Zug-Launcher/issues/new) with your Zug version, Windows version and steps to reproduce. Remove personal data from screenshots and logs first.

Zug uses Rust and GPUI. [Build and test locally](docs/development.md) or browse the [engineering specs](docs/spec/overview.md).

[MIT license](LICENSE) · [Font credits](assets/fonts/README.md)
