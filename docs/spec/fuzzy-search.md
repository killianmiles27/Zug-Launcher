# Fuzzy search & ranking

Raycast order (manual): exact alias > alias prefix > title fuzzy score > subtitle/keyword > frecency, with 3 sensitivity levels. Ours: same hard tiers on top, then one blended score. Runs off the UI thread, cancel-on-keystroke, results in the same frame for ≤50k items.

| Stage | Component | Rule | Value | Why |
|---|---|---|---|---|
| Pipeline 1 | Normalize | Lowercase, Unicode NFKD + strip diacritics (é→e, ß→ss), fold full-width chars; index both raw and folded. | - | Matches 'zurich' to 'Zürich'. |
| Pipeline 2 | Fields per item | title, acronym (word initials + CamelCase humps: 'Visual Studio Code'→'vsc'), aliases, keywords/synonyms, subtitle, exe name, path (files). | - | Each field matched separately; best field wins. |
| Pipeline 3 | Candidate generation | SIMD Smith-Waterman (frizbee) with typo tolerance: max typos = 0 for len≤3, 1 for 4–7, 2 for 8+. Prefilter on bitmask of chars. | - | Typo tolerance only where it can't add noise. |
| Pipeline 4 | Incremental narrowing | If new query extends old one, rescore only previous candidates. | - | Typing feels free at any list size. |
| Pipeline 5 | Multi-token AND | Split on spaces; every token must hit some field ('hdr toggle' → Toggle HDR). Token order free. | - | Natural word order. |
| Pipeline 6 | Rerank + tiers | Tier 0 exact alias; Tier 1 exact title / alias prefix; Tier 2 everything else by blended score. | - | Muscle memory never breaks. |
| Score | Field weight | alias 1.00 · title 0.90 · acronym 0.85 · keyword/synonym 0.70 · exe name 0.60 · subtitle 0.40 · path 0.30 | tunable |  |
| Score | Position bonuses | prefix-of-title +0.25 · word-start / CamelCase hump +0.15 per char · contiguous run +0.05 per char · exact case +0.02 | tunable | fzy-style bonuses. |
| Score | Penalties | typo −0.20 each (substitution cost lower for QWERTY-adjacent keys) · gap −0.01 per skipped char (capped) · length −0.002 per extra char | tunable | Kills scattered-letter matches like 'sleep'→'Show or Hide File Extensions'. |
| Score | Frecency | Σ over uses of 0.5^(age_days/7); stored per item; capped contribution 0.35. | half-life 7 d | Like Firefox/zoxide. |
| Score | Query learning | Map (query prefix → item) pick counts; picking X for 'te' boosts X for 'te','t'. Contribution up to 0.5, decays 30 d. | - | Raycast-style 'learns from you'. |
| Score | Type prior | app 0.10 · command 0.08 · Windows setting 0.04 · file 0.0 (files must earn it) · fallback − | tunable |  |
| Score | Popularity prior (cold start) | Small prior list of common apps/commands; obscure system tools (Application Verifier, Authorization Manager, App Cert Kit) get −0.15 until used. | - | Fixes 'a' → 'Application Verifier (WOW)'. |
| Score | Context boosts | Running app +0.03; same hour-of-day habit +0.05; files under build/vendor/cache dirs −0.2. | - |  |
| Short queries | 1–2 chars | Only prefix / word-start / acronym matches allowed; ranked mostly by frecency + query learning. | - | One-letter launching like Raycast power users do. |
| Sensitivity | High / Medium / Low | min score 0.55 / 0.40 / 0.25 and max typos 0 / table / table+1 | default Medium |  |
| Synonyms | Synonym table | shutdown↔power off, trash↔recycle bin, wifi↔wi-fi↔wireless, sound↔audio↔volume, settings↔preferences↔options, kill↔force quit↔end task, screenshot↔snip, dark mode↔theme… | ~300 pairs | Ships as editable synonyms.toml. |
| Layout typo | Wrong keyboard layout | If no results, retry query transliterated between active layouts (e.g. typed with Russian layout on). | - | Bonus. |
| Naming rule | Command names | Verb + Object, consistent verbs: Open, Search, Create, Toggle, Turn On/Off, Set, Show, Move, Switch, Copy, Paste, Quit. Never 'Manage X Stuff'. | - | Predictable searching. |
| Explainability | Debug overlay | Ctrl+Alt+D on a result shows score breakdown; 'Reset Ranking' per item. | - | Lets you tune weights. |

Test queries live in `tests/ranking.toml` (run by `cargo xtask check`).
