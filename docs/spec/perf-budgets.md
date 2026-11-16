# Perf budgets

Machine-checked values live in `perf-budgets.toml`.

| Metric | Raycast (published / observed) | Our target | How we measure |
|---|---|---|---|
| Hotkey → window visible | Not published; v2.8 fixed slow show after idle | < 16 ms (1 frame) p95 | ETW trace WM_HOTKEY → Present |
| Keystroke → results painted (10k items) | Not published; v2: root search ~50% faster | < 8 ms p95 | Internal timer + frame timestamps |
| Keystroke → results (1M files) | File Search up to 6× faster in v2.8 | < 20 ms p95 | Bench on full C: index |
| Idle RAM (all processes) | Reported ~300–500 MB (WebView2 + Node + .NET host) | < 60 MB without extensions/AI windows | Private working set sum |
| Idle CPU | - | 0.0% (no polling; event-driven only) | Process Explorer over 10 min |
| Cold start to ready | - | < 200 ms | Process start → hotkey registered |
| Initial file index (1M files, NTFS) | - | < 3 s | MFT enumeration |
| Index memory (1M files) | v2.8: peak memory down ~80% | < 120 MB in indexer service | Compact path tree + interned names |
| Installer / binary size | - | < 25 MB | Release build, LTO, strip |
| Extension (WASM) idle cost | Node process per extension host | < 3 MB each, 0 CPU |  |
| Frame rate | WebView (60 Hz vsync) | Native refresh rate (120/144 Hz) during animations, 0 frames when idle | PresentMon |
