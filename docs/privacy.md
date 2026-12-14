# Privacy and local data

Zug runs in the background while its window is hidden. Quit it from the tray to stop background activity. Hiding the window with Esc leaves it running.

## Clipboard history

Starting with v0.5.0, capture requires **Settings → General → Save clipboard history**. Quit and reopen Zug to start capture. Turning the setting off stops capture when Zug reloads the configuration. Quit Zug to stop it immediately. An older configuration without this preference starts with capture off.

When enabled, Zug listens for copies across apps. It uses Windows data protection for clipboard content. Treat the database and its metadata as sensitive. Filters can miss passwords, private messages and other sensitive text. The default retention period is 90 days. Pinned items survive normal pruning and Clear History.

Disabling capture leaves earlier data intact. To remove **all** local clipboard history, including pins, quit Zug and remove `clipboard.db` and its matching `-wal` and `-shm` files if present from `%LOCALAPPDATA%\Zug`. This cannot be undone. Windows clipboard history is separate.

## Where to look

| Windows location | Contents |
| --- | --- |
| `%APPDATA%\Zug` | Configuration, snippets, quicklinks and provider settings |
| `%LOCALAPPDATA%\Zug` | Local app data, including the clipboard database when used and diagnostic logs |
| Windows Credential Manager | AI provider credentials under `ZugLauncher/ai/` |
| `%LOCALAPPDATA%\Programs\Zug` | Installed program and uninstaller |

These profile locations can outlive an uninstall. Back up wanted snippets and settings before removing app data. Remove only Zug credentials in Credential Manager. Search and file indexes can reveal names and paths. Review any synced folders and backups separately.

## What can leave your PC

- Update checks contact GitHub for release metadata. Downloads use GitHub release assets.
- AI features send prompts and any included selection, files or context to the configured endpoint. Review the provider and its data policy before sending private information.
- Links, web searches, extensions and scripts can contact external services. Review scripts before running them. They can act with your Windows account’s permissions.

Review debug reports, logs and screenshots before sharing them. Redact usernames, file paths, queries, window titles, clipboard text, access tokens and private URLs. Never attach your configuration directory or databases to a public issue.
