# Using Zug

## Verify a download

Download `SHA256SUMS.txt` and your chosen file from the **same** [GitHub release](https://github.com/killianmiles27/Zug-Launcher/releases/latest). In PowerShell, open the download folder and run the following, substituting your exact filename.

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath .\Zug-Setup-v0.5.0-win64.exe
Get-Content .\SHA256SUMS.txt
```

Compare all 64 characters with the line for that filename. Letter case does not matter. If they differ, discard the download. The checksum checks file integrity. It comes from the same GitHub account as the file, and the executable has no publisher signature.

## The shortcut does nothing

Check the hidden icons in the Windows system tray. If Zug is running, open it there. Press **Ctrl+,** and change the launcher shortcut in **General**. Another launcher or PowerToys Run may already use **Alt+Space**. Check that hotkeys are active in Zug’s tray menu.

## Search and act

| Key | In the launcher |
| --- | --- |
| ↑ / ↓ | Move through results |
| Enter | Run the action shown in the footer |
| Ctrl+K | Open actions for the selected result |
| Tab | Open Quick AI from root search |
| Ctrl+, | Open Settings |
| Esc | Back out of a view or hide Zug |

For a file, run **Search Files**, then type a distinctive part of its name. For copied text, enable history in **General**, quit and reopen Zug, copy a test sentence and run **Clipboard History**. Copies made while capture was off are unavailable.

## Update or uninstall

Use **Check for Updates** in the tray menu. If an update fails, quit Zug and download the latest installer or a fresh portable archive. Keep the launcher and its indexer from the same release together.

For an installed copy, open **Windows Settings → Apps → Installed apps → Zug Launcher → Uninstall**. For a portable copy, disable startup at login, quit Zug and remove the extracted folder. See [local data](privacy.md) before deleting settings or old history.
