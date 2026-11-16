# Raycast pain points we fix

| Raycast issue | Our fix | Where |
|---|---|---|
| BYOK and custom/local models need Pro (v2.2) | All AI with your own keys, free, direct from device | AI-02 |
| Free trial ends → Quick AI shows 'Upgrade to Pro' (your screenshot) | No account, no trial, no paywall | AI-01 |
| Heavy stack: .NET/WPF host + WebView2 React UI + Node backend; users report ~300–500 MB | Single native Rust process on hot path; target <60 MB idle | Perf Budgets |
| WebView2 process crashes needed auto-recovery (v2.8) | No WebView in core | CORE-20 |
| Slow to show after idle (fixed v2.8) | Pre-warmed window, retained GPU surface | CORE-03 |
| Fuzzy noise: 'a' → Application Verifier (WOW); 'sleep' → Show or Hide File Extensions; 'hdr' → deep build folders | Popularity prior, stricter scattered-match penalty, path depth penalty | Fuzzy Search |
| Theme switch flashes / gray backgrounds (fixed v2.10) | Native backdrop + tokens swap in one frame | CORE-10 |
| Night Light toggle could break Night Light (fixed v2.0) | Per-build tested registry writer + backup/restore of blob | SYS |
| Alt-based hotkeys stole focus from text fields; ghost hotkeys for deleted commands | Hotkey registry rebuilt from config on every change | SRCH-07 |
| Apps launched from Raycast ran inside its package sandbox (fixed v2.8) | Unpackaged app; launch with ShellExecuteEx outside any job | APP-04 |
| Theme Studio, unlimited clipboard history, Cloud Sync are Pro | Free: themes as TOML, unlimited history, folder sync | DATA |
| Removed Tab-to-browse on file results to avoid Quick AI conflict (v0.68) | Tab = Quick AI only from plain query; folder browsing via path mode / Shift+Tab | SRCH-17 |
| Hyper key + Office key collision is easy to hit | Auto-neutralize ms-officeapp shortcuts when Hyper enabled | WINT-04 |
