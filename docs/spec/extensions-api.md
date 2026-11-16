# Extensions API

| Group | API | Details | In Raycast API? |
|---|---|---|---|
| UI | List | Sections, items (title, subtitle, icon, accessories, keywords), detail pane, search bar accessory dropdown, pagination, filtering on/off, isLoading | Yes |
| UI | Grid | Columns, aspect ratio, sections, image cells | Yes |
| UI | Detail | Markdown body + metadata panel (labels, tags, links) | Yes |
| UI | Form | TextField, PasswordField, TextArea, Checkbox, Dropdown, TagPicker, DatePicker, FilePicker, Separator, validation | Yes |
| UI | ActionPanel / Action | Sections, submenus, shortcuts; built-ins: CopyToClipboard, Paste, OpenInBrowser, Open, OpenWith, ShowInExplorer, Push, SubmitForm, Trash, CreateSnippet, CreateQuicklink | Yes |
| UI | Tray menu (MenuBarExtra equivalent) | Tray icon + menu items with refresh interval | Yes (Windows mapping) |
| UI | Table, Chart (ours) | Sortable table; sparkline/bar chart cells | No — ours |
| Feedback | Toast, HUD, Alert (confirm) | Styles: success/failure/animated; primary/secondary actions | Yes |
| Data | LocalStorage, Cache | Per-extension KV and size-capped cache | Yes |
| Data | Preferences | Extension + command preferences, typed, required/optional; password prefs in Credential Manager | Yes |
| System | Clipboard (copy, paste, read, clear) | Text, html, file | Yes |
| System | getSelectedText / getSelectedExplorerItems | UIA / IShellWindows | Yes (Finder → Explorer) |
| System | open / showInExplorer / trash | Shell | Yes |
| System | environment | appVersion, theme, launchType, supportPath, assetsPath, textSize | Yes |
| System | launchCommand / deeplinks / arguments | Launch other commands with args/context | Yes |
| System | Background refresh | interval (e.g. 10m) for no-view/menu commands | Yes |
| Auth | OAuth PKCE client | Loopback redirect; token storage | Yes |
| AI | AI.ask / AI tools | Uses user's configured model; tools callable from AI chat (@extension) | Yes (BYOK, free) |
| Hooks (ours) | on clipboard / app focus / file change / schedule | Event subscriptions with capability checks | No — ours |
| Root (ours) | Root search provider | Stream results into root search with own keywords + prior | No — ours |
| Security (ours) | Capability manifest | net: [domains], fs: [paths], clipboard: read\|write, shell: [allowed exes], input-injection | No — ours |
| Dev (ours) | zug dev | Hot reload, logs panel, inspector of rendered tree | Raycast has `ray develop` |
