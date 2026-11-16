# Zug Launcher — product overview

- **Name:** Zug Launcher (binary zug.exe, CLI zugctl, deeplinks zug://, config %APPDATA%\Zug). Logo: the Zugspitze peak.
- **Goal:** Personal-use Raycast clone for Windows: same feel and layout, dark blue/black liquid-glass look, lighter and faster, BYOK AI with no subscription, better fuzzy search, stronger extension system.
- **Launcher hotkey:** Alt+Space (Tab from root search → Quick AI)
- **Core rule:** Native Rust everywhere on the hot path (hotkey → window → search → render). No WebView, no Node in the core. Anything slow lives in a child process.
- **Spec date:** 2026-11-16 · researched against Raycast for Windows v2.x (Oct 2026)
- **Priority key:** P0 MVP · P1 parity core · P2 parity extras · P3 stretch
- **Phase key:** 1 Shell + search · 2 Daily drivers (files, clipboard, snippets, windows, system) · 3 AI · 4 Extensions · 5 Polish & extras

Sources: see `sources.md`.
