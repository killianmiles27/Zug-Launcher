# Win32 APIs, hooks & gotchas

| Capability | API / hook | windows-rs feature(s) | Privilege | Gotchas |
|---|---|---|---|---|
| Global hotkey | RegisterHotKey / WM_HOTKEY | Win32_UI_Input_KeyboardAndMouse | User | Fails if combo already registered by another app → fall back to LL hook. |
| Low-level keyboard hook | SetWindowsHookExW(WH_KEYBOARD_LL) | Win32_UI_WindowsAndMessaging | User | Dedicated thread with its own message loop; callback must return in <~300 ms (LowLevelHooksTimeout) or Windows silently removes it. Never do work in the callback — push to channel. Doesn't see input to elevated windows unless we're elevated. |
| Synthesize input | SendInput (KEYEVENTF_UNICODE, scan codes) | Win32_UI_Input_KeyboardAndMouse | User | UIPI blocks injecting into higher-integrity windows. Mark own events (dwExtraInfo) to ignore them in the hook. |
| Foreground control | SetForegroundWindow, AllowSetForegroundWindow, AttachThreadInput | Win32_UI_WindowsAndMessaging | User | Allowed right after WM_HOTKEY; fallback: AttachThreadInput to foreground thread. |
| Foreground change events | SetWinEventHook(EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT) | Win32_UI_Accessibility | User | Used by game mode, focus, auto-quit, MRU window list. |
| Window enumeration | EnumWindows, GetWindowTextW, GetWindowThreadProcessId, QueryFullProcessImageNameW | Win32_UI_WindowsAndMessaging, Win32_System_Threading | User | Filter cloaked windows (DWMWA_CLOAKED) and tool windows. |
| Window placement | SetWindowPos, GetWindowPlacement, DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) | Win32_Graphics_Dwm | User | Compensate invisible resize borders (~7px) for pixel-exact snapping. |
| Live window thumbnails | DwmRegisterThumbnail / DwmUpdateThumbnailProperties | Win32_Graphics_Dwm | User | Zero-copy live previews in Switch Windows. |
| Backdrop / glass | DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR), DwmExtendFrameIntoClientArea | Win32_Graphics_Dwm | User | Backdrop type needs Win11 22H2 (build 22621)+. Win10: SetWindowCompositionAttribute accent (undocumented). |
| Rendering | Direct3D 11 + DXGI flip-model swapchain + DirectComposition | Win32_Graphics_Direct3D11, Dxgi, DirectComposition | User | What GPUI uses on Windows; transparent per-pixel alpha via DComp. |
| Text | DirectWrite (+ color fonts for emoji) | Win32_Graphics_DirectWrite | User |  |
| DPI | SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2), GetDpiForMonitor, WM_DPICHANGED | Win32_UI_HiDpi | User | Also in app manifest. |
| Clipboard listen | AddClipboardFormatListener / WM_CLIPBOARDUPDATE | Win32_System_DataExchange | User | OpenClipboard can fail if another app holds it — retry with backoff (5×20 ms). |
| Clipboard read/write | EnumClipboardFormats, GetClipboardData, SetClipboardData, RegisterClipboardFormatW | Win32_System_DataExchange, Win32_System_Memory | User | Formats: CF_UNICODETEXT, 'HTML Format', 'Rich Text Format', CF_DIBV5, 'PNG', CF_HDROP; sensitivity markers. |
| App list | SHGetKnownFolderItem(FOLDERID_AppsFolder) + IEnumShellItems; IShellLinkW | Win32_UI_Shell | User | Covers Win32 + MSIX; AUMID from PKEY_AppUserModel_ID. |
| Launch | ShellExecuteExW (verbs open/runas/properties), IApplicationActivationManager | Win32_UI_Shell | User | Don't launch children inside our Job object (Raycast bug: apps showed under Raycast in Task Manager). |
| Icons | IShellItemImageFactory::GetImage | Win32_UI_Shell | User | Run on a COM STA worker pool. |
| File index (fast) | DeviceIoControl FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL | Win32_System_Ioctl, Win32_Storage_FileSystem | Admin (volume handle) | Run in elevated service; stream to UI via named pipe with ACL limited to current user. |
| File watch (fallback) | ReadDirectoryChangesW | Win32_Storage_FileSystem | User | For non-NTFS volumes and Start Menu folders. |
| Explorer integration | SHOpenFolderAndSelectItems, IShellWindows, IFolderView2, IFileOperation | Win32_UI_Shell | User | Reveal, read Explorer selection, recycle with undo. |
| UI Automation | IUIAutomation, TextPattern, IsPassword, FocusedElement | Win32_UI_Accessibility | User | Selected text, password-field detection, window text for AI context. |
| Screen capture | Windows.Graphics.Capture (GraphicsCaptureItem) / BitBlt fallback | Graphics_Capture (WinRT) | User | For AI screenshots; yellow border can be disabled on Win11. |
| OCR | Windows.Media.Ocr.OcrEngine | Media_Ocr (WinRT) | User | On-device, free. |
| Media control | GlobalSystemMediaTransportControlsSessionManager | Media_Control (WinRT) | User | Now playing + targeted play/pause/seek. |
| Audio | IMMDeviceEnumerator, IAudioEndpointVolume, IAudioSessionManager2, IPolicyConfig (undocumented) | Win32_Media_Audio, Win32_Media_Audio_Endpoints | User | IPolicyConfig needed for default-device switching. |
| Display | DisplayConfigGetDeviceInfo / DisplayConfigSetDeviceInfo (advanced color / HDR) | Win32_Devices_Display | User |  |
| Brightness | WMI WmiMonitorBrightnessMethods; dxva2 SetVCPFeature (DDC/CI) | Win32_Devices_Display | User |  |
| Power | SetSuspendState, LockWorkStation, InitiateShutdownW, AdjustTokenPrivileges(SE_SHUTDOWN_NAME) | Win32_System_Power, Win32_System_Shutdown, Win32_Security | User |  |
| Wi-Fi | WlanOpenHandle, WlanEnumInterfaces, WlanScan, WlanGetAvailableNetworkList, WlanConnect | Win32_NetworkManagement_WiFi | User |  |
| Radios | Windows.Devices.Radios.Radio / RadioManager | Devices_Radios (WinRT) | User | Wi-Fi/Bluetooth on-off. |
| Virtual desktops | IVirtualDesktopManager (public) + IVirtualDesktopManagerInternal (undocumented) | COM | User | Internal GUIDs change between Windows builds — keep a per-build table. |
| Credentials | CredWriteW / CredReadW, CryptProtectData | Win32_Security_Credentials, Win32_Security_Cryptography | User | API keys + clipboard DB key. |
| Theme | Registry Personalize keys + WM_SETTINGCHANGE('ImmersiveColorSet') | Win32_System_Registry | User |  |
| Game detection | SHQueryUserNotificationState | Win32_UI_Shell | User | QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_BUSY, QUNS_PRESENTATION_MODE. |
| Startup | HKCU Run key / Task Scheduler ITaskService | Win32_System_TaskScheduler | User / Admin | Task with highest privileges lets hooks see elevated windows. |
| Process isolation | CreateJobObjectW + JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE + memory limits | Win32_System_JobObjects | User | Extensions, scripts, AI tools. |
| Single instance & IPC | CreateMutexW; CreateNamedPipeW | Win32_System_Pipes, Win32_System_Threading | User |  |
