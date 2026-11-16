# Stack & crates

| Layer | Choice | Crates | Why | Alternatives |
|---|---|---|---|---|
| UI framework | GPUI (Zed's GPU UI; DirectX 11 + DirectComposition on Windows) | gpui 0.2.2 (`default-features = false`; `/MANIFEST:EMBED` Common-Controls v6 in `zug-app/build.rs`) + gpui-component | Zed-grade text & perf, retained GPU, IME, accessibility via AccessKit | Slint, iced, Freya, egui (egui looks less native) |
| Win32 bindings | windows-rs | windows, windows-core | Official Microsoft bindings for all Win32 + WinRT | winapi (legacy) |
| Async | tokio (background), GPUI executors (UI) | tokio |  |  |
| Fuzzy | frizbee (SIMD Smith-Waterman, typo-resistant) | frizbee; nucleo-matcher as fallback | Benchmarks claim several× faster than nucleo/fzf; typo tolerance | nucleo only |
| Storage | SQLite (WAL) | rusqlite (bundled) | Frecency, clipboard, chats, history | redb |
| Config | TOML files + live reload | toml_edit, serde, notify | Human-editable, comments preserved |  |
| File index | MFT + USN journal in elevated service | usn-journal-rs / ntfs-reader, windows-service | Everything-class speed | Walk-only (slower) |
| Content search (opt.) | tantivy | tantivy |  | Windows Search via OLE DB |
| Calculator | fend-core | fend-core, chrono-tz | Units, arbitrary precision | Own parser |
| Markdown & code | pulldown-cmark + syntect | pulldown-cmark, syntect |  | comrak, tree-sitter-highlight |
| SVG / images | resvg, image, WIC | resvg, image | Logo, icons, previews |  |
| HTTP & SSE | reqwest (rustls) + eventsource-stream | reqwest, eventsource-stream | AI streaming |  |
| MCP | Official Rust MCP SDK | rmcp | AI tools |  |
| Secrets | Credential Manager | keyring |  |  |
| Extensions | WASM component model | wasmtime, wit-bindgen | Sandboxed, light, multi-language | Node (compat only) |
| Speech | whisper.cpp + WASAPI | whisper-rs, cpal | Local dictation | Cloud STT via key |
| Updater | Velopack | velopack | Delta updates, installer | cargo-dist + own updater |
| Logging | tracing | tracing, tracing-subscriber, tracing-appender |  |  |
| Process layout | zug.exe (UI + hotkeys + search) · zug-indexer.exe (elevated service) · zug-ext-host.exe (wasmtime) · node (compat, on demand) | - | Hot path in one process; crashes isolated | Raycast: .NET/WPF host + WebView2 React UI + Node backend |
