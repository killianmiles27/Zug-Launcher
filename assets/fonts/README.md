# Bundled fonts

Self-hosted typefaces for the Birch Paper / Moonlit Pine design system. All
three are SIL Open Font License 1.1; the license texts sit next to the files.
The launcher embeds these bytes at compile time (`crates/zug-app/src/assets.rs`,
`FONTS`) and registers them with GPUI's platform text system through
`register_bundled_fonts`, so no system install is required.

| File | Family | Style | Weight | Source |
|---|---|---|---|---|
| `Archivo-Regular.ttf` | Archivo | Regular | 400 | Omnibus-Type/Archivo `fonts/ttf/` |
| `Archivo-Medium.ttf` | Archivo | Medium | 500 | Omnibus-Type/Archivo `fonts/ttf/` |
| `Archivo-SemiBold.ttf` | Archivo | SemiBold | 600 | Omnibus-Type/Archivo `fonts/ttf/` |
| `Archivo-Bold.ttf` | Archivo | Bold | 700 | Omnibus-Type/Archivo `fonts/ttf/` |
| `Newsreader-Regular.ttf` | Newsreader | Regular | 400 | productiontype/Newsreader variable font, instanced |
| `Newsreader-Medium.ttf` | Newsreader | Medium | 500 | productiontype/Newsreader variable font, instanced |
| `Newsreader-SemiBold.ttf` | Newsreader | SemiBold | 600 | productiontype/Newsreader variable font, instanced |
| `Newsreader-Italic.ttf` | Newsreader | Italic | 400 | productiontype/Newsreader italic variable font, instanced |
| `JetBrainsMono-Regular.ttf` | JetBrains Mono | Regular | 400 | JetBrains/JetBrainsMono `fonts/ttf/` |
| `JetBrainsMono-Medium.ttf` | JetBrains Mono | Medium | 500 | JetBrains/JetBrainsMono `fonts/ttf/` |

Sources (pinned):

- Archivo: <https://github.com/Omnibus-Type/Archivo> at `2111276`
- Newsreader: <https://github.com/productiontype/Newsreader> at `cfcb4f7`
- JetBrains Mono: <https://github.com/JetBrains/JetBrainsMono> at `1937130`

## Why static faces, and why the name tables were normalized

GPUI asks DirectWrite for a family plus a weight (e.g. Archivo 600). Static
faces give DirectWrite a real face per weight; variable fonts would resolve at
their default instance. Upstream static files carry legacy RIBBI names
(`Archivo Medium` as family, `Regular` as style) and JetBrains Mono's Medium
declares `usWeightClass = 436`. All files here were re-named to one family per
typeface with the proper style names and weights (`Archivo` /
`SemiBold` / 600), so `family = "Archivo"` + weight 600 selects SemiBold.
Outlines, metrics and kerning are untouched.

Newsreader only ships as a variable family upstream, so the four faces were
instanced with `fontTools.varLib.instancer` at optical size 16 (the UI uses
20–28 px), then named `Newsreader` with the weights above.

## Verifying

Every file is a real sfnt (magic `00 01 00 00`), at least 100 KB, parses in
fontTools with a full cmap, and is covered by
`assets::tests::bundled_fonts_are_real_ttf_files`.
