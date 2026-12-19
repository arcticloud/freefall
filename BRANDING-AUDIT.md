# Branding audit

Branch: `branding/heffy-public` (based on `arcticloud/heffy-024`, 0.2.4)
Scope: public surface is **Heffy**; internal source identifiers stay `freefall` for now.

## What changed in this pass

### Public surface (user-facing)

- **README.md**: Heffy hero image (`docs/assets/heffy-product.png`), demo GIF (`docs/assets/heffy-demo.gif`), architecture diagram and link to `ARCHITECTURE.md`; fixed the default-mode claim (setup asks once — **Do it for me** / Background recommended, or **Only show me** / Dry-run; `heffy-cli` still defaults to Dry-run); all repo links point to `arcticloud/heffy`; exactly one subtle attribution line at the very end: `Heffy began as a fork of Freefall by Walid Boulanouar (MIT).`
- **docs/i18n/README.*.md** (10 translations): removed the Freefall attribution paragraph; added the Heffy hero image; updated repo links (already `arcticloud/heffy`); fixed the two stale claims: start-mode default (setup recommends Background) and self-update (signed update manifest, installs on Quit/Restart). Remaining `freefall` hits are only Cargo crate names (`freefall-app`, `freefall-windows`).
- **Architecture docs**: new `ARCHITECTURE.md` with 3 Mermaid diagrams (components, request/safety/acting flow, install/update trust pipeline) and 3 rendered PNGs:
  - `docs/assets/heffy-architecture.png`
  - `docs/assets/heffy-safety-flow.png`
  - `docs/assets/heffy-update-pipeline.png`
  Sources live in `docs/diagrams/{architecture,safety-flow,update-pipeline}.html` + `diag.css` (site visual system: off-white, ink, pink, mono pills, Zalando/JetBrains Mono).
- **Site**: fixed all `arcticloud/freefall` links, footer attribution and stale dry-run default in `site/src/index.html`; regenerated `site/index.html` with `python3 site/build.py`; fixed concept pages (`site/concepts/*.html`, links/titles/footer/panel image); replaced `site/assets/img/og.png` with the new 1200×630 Heffy OG card.
- **Visuals**: kept `docs/assets/heffy-product.png` (1600×1000 hero composite, source `site/_compose_product.html`), added `site/_compose_og.html` (source for OG), `docs/assets/heffy-demo.gif` (816×460, 14 s, from existing `site/assets/video/hero-tight.mp4` via ffmpeg palette) and poster `docs/assets/heffy-demo-poster.png`. Compose HTML now references repo files, no `/tmp` paths.
- **WebP recompression**: reverted all `site/assets/img/*.webp` recompression. The previous pass collapsed all four `panel-*.webp` files to the same image (identical MD5, 15192 bytes) and changed `screen-confirm-800.webp` visibly (RMSE ~0.24); originals are back. Kept `og.png` (new Heffy card).
- **docs/install.sh**: clearly marked **LEGACY** (upstream macOS/Linux script; Heffy preview is Windows-only, points to `scripts/install.ps1` and README); repo URL updated to `arcticloud/heffy`; legacy asset names (`Freefall-macOS.dmg`, etc.) and `FREEFALL_*` env vars kept so existing tests still pass.
- **CONTRIBUTING.md / SECURITY.md / clients docs**: fixed "Dry-run stays the default" rule (setup recommends Background; CLI stays Dry-run); fixed stale `Freefall's` brand words in `clients/windows/README.md`; `clients/MONOREPO.md` now says Heffy; added a note that internal source names are still `freefall` and tracked in `BRANDING-TASKS.md`; SECURITY `/tmp` command references labeled as internal CLI names.
- **Verification**: added `scripts/check_public_brand.py` (Markdown/HTML relative assets, site build, public Freefall grep/allowlist, legacy script, old URLs, required visuals/Mermaid).

### Legal (unchanged on purpose)

- `LICENSE` keeps both copyright lines (`Heffy contributors` + `Freefall contributors`).
- `clients/windows/packaging/THIRD-PARTY-NOTICES.txt` keeps the Freefall section and `https://github.com/walidboulanouar/freefall`; `tests/test_brand.py` asserts it.
- `clients/windows/packaging/LICENSE.txt` (shown in the app) stays Heffy-only.

## Remaining `freefall` references (exact counts)

Measured with `git grep -I -i freefall` on the tree **excluding `BRANDING-AUDIT.md` and `BRANDING-TASKS.md`** (which deliberately mention the old name):
**4,521 matching lines in 652 files**.

| Category | Lines | Files |
|---|---:|---:|
| Python tests & fixtures (`tests/`, `benchmarks/`) | 1,869 | 235 |
| macOS Swift app (`app/`) — targets `FreefallApp`, `FreefallClient`, `FixtureApp`, bundle names | 824 | 167 |
| Rust/Swift clients other (`clients/core`, `protocol`, `windows`, `linux`, `brain`, docs, scripts) | 800 | 106 |
| Rust Windows desktop app (`clients/windows-app`) | 444 | 48 |
| Python package sources (`src/freefall/*`) | 255 | 55 |
| `scripts/` (build/CI/release scripts, `check_public_brand.py`) | 142 | 12 |
| Build/config (`Makefile`, `pyproject.toml`, `.env.example`) | 38 | 3 |
| Legacy `docs/install.sh` | 38 | 1 |
| `HANDOFF-0.2.4-*.md` internal handoff docs | 34 | 2 |
| `.github/` CI workflows | 24 | 2 |
| Translated READMEs (`docs/i18n/`) — crate names only | 20 | 10 |
| Root public docs (`README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `BENCHMARKS.md`, `ARCHITECTURE.md`) | 14 | 5 |
| Protocol schema/keys (`protocol/`) | 11 | 3 |
| Legal (`LICENSE`, `THIRD-PARTY-NOTICES.txt`) | 5 | 2 |
| `docs/releasing-updates.md` (`src/freefall/update_keys.json` path) | 3 | 1 |
| `site/` | 0 | 0 |

### Remaining public-surface hits after this pass

- `README.md`: 2 Cargo crate names in build/test commands (`freefall-app`, `freefall-windows`) + the single attribution line.
- `docs/i18n/README.*.md`: only `freefall-app` / `freefall-windows` in build/test commands.
- `site/` (HTML, src, concepts, alternatives, llms.txt): **zero**.
- `ARCHITECTURE.md`: internal paths/names only (`src/freefall`, `freefall-*` noted as pending rename).
- `docs/install.sh`: 38 lines, all under the **LEGACY** header (legacy asset names, env vars, macOS app name).
- `LICENSE`, `THIRD-PARTY-NOTICES.txt`: legal attribution.
- `CONTRIBUTING.md`: internal package path, protocol filename, crate/env note.
- `SECURITY.md`: `freefall connect`, `freefall run` internal command names.
- `BENCHMARKS.md`: `FREEFALL_MODELS_DIR` env var.
- `clients/*`: technical crate/binary/env names in READMEs (`freefall-app`, `freefall-windows.exe`, `FREEFALL_*`, `freefall serve`, etc.); no stale "Freefall's" brand sentences left.
- `protocol/`: filename `freefall-protocol.v1.json`, `$id` `urn:freefall:protocol:v1`, title "Freefall client-brain protocol v1", examples (`Freefall.app/0.2`, `freefall/0.2`) and `keys.v1.json` about text (asserted by tests).
- `docs/releasing-updates.md`: `src/freefall/update_keys.json` path.
- `HANDOFF-0.2.4-*.md`: internal working paths/crates (public repo files, but handoff notes).

## Checks run

```text
python3 scripts/check_public_brand.py     # all public branding checks passed
python3 site/build.py                     # index.html written for Heffy
sh -n docs/install.sh                     # syntax ok
git diff --stat
```

No code paths changed; no Python/Rust test environment was installed in this sandbox (pytest/freefall not present), so only docs/site/script checks + install.sh smoke were run here. `tests/test_install_script.py` expectations (legacy asset names, env vars) were preserved.
