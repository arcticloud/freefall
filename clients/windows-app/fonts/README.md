# Fonts for Settings > Appearance > Font

Three open-licence typefaces a person can choose for the question pill on the desktop and for the panel, besides the
Windows system font (Segoe UI Variable). Each folder holds the font and its licence, the SIL Open Font License 1.1
(`OFL.txt`).

| Setting (`font`) | Folder | File | SHA-256 |
|---|---|---|---|
| `atkinson` | `atkinson-hyperlegible/` | `AtkinsonHyperlegibleNext-wght.ttf` | `5a455d1cfa099b601ab70751bb9673e8fe1854dc4500c80e1a220d0d75e31745` |
| `lexend` | `lexend/` | `Lexend-wght.ttf` | `3add53e641fbc81da64da4bb254285e2831b52b029527bc0714e2b9610832ee6` |
| `source-sans` | `source-sans-3/` | `SourceSans3-wght.ttf` | `042fe2cc0b933e328410d7acbd0aa6a1873dca5aef81875f4bc214b08825c7b9` |

The files are the variable fonts Google Fonts publishes in `https://github.com/google/fonts` (`ofl/atkinsonhyperlegiblenext`,
`ofl/lexend`, `ofl/sourcesans3`), unchanged except that the file names lose the `[wght]` brackets. Their named weights
(Regular, SemiBold and the rest) come with them.

Atkinson Hyperlegible Next and Lexend cover Latin and Latin Extended; Source Sans 3 covers Cyrillic and Greek too. Text in
a script a face does not cover is set by Windows in its system fallback font, and the overlay measures it that way.

How they are used:

- **The overlay** (`src/overlay/fonts.rs`) compiles the files into heffy.exe and loads them as a private DirectWrite font
  collection from memory. Nothing is installed into Windows and no font file is read at run time. A test pins every file
  by the SHA-256 above.
- **The installer** (`clients/windows/packaging/build-msi.ps1`) ships `fonts\<folder>\*.ttf` and `OFL.txt`, and
  `THIRD-PARTY-NOTICES.txt` names the three faces.
- **The pages** use their own subsets in `<folder>/web/`, inlined into the page, with a copy of the family's `OFL.txt`
  next to them. `THIRD-PARTY-NOTICES.txt` says heffy.exe carries these smaller cuts too. A cut is a modified version
  under the OFL, and Source Sans 3 reserves the name 'Source', so its cut is renamed "Heffy Sans Narrow" inside the font
  and the pages use that name; Appearance still shows "Source Sans 3". A test in `src/ui/page.rs` checks that no cut
  carries a reserved name.

To update a face, replace the file, put its new SHA-256 into `src/overlay/fonts.rs`, this table and
`tests/test_overlay_fonts.py`, and run `cargo test -p freefall-app` and `pytest tests/test_overlay_fonts.py`: the fit tests
of the question pill measure every face again.
