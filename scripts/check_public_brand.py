#!/usr/bin/env python3
"""Check the public branding surface and relative asset paths.

Run from anywhere:  python3 scripts/check_public_brand.py
Exit code 0 means every check passed.
"""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys
from urllib.parse import unquote

ROOT = pathlib.Path(__file__).resolve().parents[1]
errors: list[str] = []


def fail(msg: str) -> None:
    errors.append(msg)
    print(f"FAIL  {msg}")


def ok(msg: str) -> None:
    print(f"ok    {msg}")


def check_md_assets() -> None:
    md_files = [
        ROOT / "README.md",
        ROOT / "ARCHITECTURE.md",
        ROOT / "CONTRIBUTING.md",
        ROOT / "SECURITY.md",
        ROOT / "BRANDING-AUDIT.md",
        ROOT / "BRANDING-TASKS.md",
        *sorted((ROOT / "docs").rglob("*.md")),
    ]
    md_files = [p for p in md_files if p.exists()]
    img_re = re.compile(r"!\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
    html_img_re = re.compile(r"<img[^>]+src=\"([^\"]+)\"", re.I)
    count = 0
    for path in md_files:
        text = path.read_text(encoding="utf-8")
        for m in list(img_re.finditer(text)) + list(html_img_re.finditer(text)):
            raw = m.group(1).strip()
            if raw.startswith(("http://", "https://", "data:", "mailto:", "#")):
                continue
            target = unquote(raw.split("#", 1)[0].split("?", 1)[0])
            if not target:
                continue
            resolved = (path.parent / target).resolve()
            count += 1
            if not resolved.exists():
                fail(f"{path.relative_to(ROOT)}: missing image asset {raw!r} -> {resolved}")
    ok(f"markdown image paths checked ({count} references)")


def check_html_assets() -> None:
    html_files = [ROOT / "site" / "index.html", *sorted((ROOT / "site").rglob("*.html"))]
    seen: set[pathlib.Path] = set()
    attr_re = re.compile(r"(?:src|href)=\"([^\"]+)\"", re.I)
    count = 0
    for path in html_files:
        if path in seen:
            continue
        seen.add(path)
        text = path.read_text(encoding="utf-8")
        # Built index lives at site/, the template src/index.html resolves from site/ too.
        base = ROOT / "site" if path == ROOT / "site" / "src" / "index.html" else path.parent
        for m in attr_re.finditer(text):
            raw = m.group(1).strip()
            if not raw or raw.startswith(("http://", "https://", "mailto:", "#", "data:", "javascript:", "{{")):
                continue
            if raw.startswith("/"):
                continue
            target = unquote(raw.split("#", 1)[0].split("?", 1)[0])
            if not target:
                continue
            resolved = (base / target).resolve()
            count += 1
            if not resolved.exists():
                fail(f"{path.relative_to(ROOT)}: missing asset {raw!r} -> {resolved}")
    ok(f"html asset paths checked ({count} references in {len(seen)} files)")


def check_site_build() -> None:
    r = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT, capture_output=True, text=True)
    if r.returncode != 0:
        fail(f"site/build.py failed: {r.stderr.strip()}")
        return
    built = (ROOT / "site" / "index.html").read_text(encoding="utf-8")
    if "{{" in built:
        fail("site/index.html still has template placeholders")
    if "arcticloud/freefall" in built:
        fail("site/index.html still links to arcticloud/freefall")
    ok("python3 site/build.py writes site/index.html")


def read_public(path: pathlib.Path) -> str:
    return path.read_text(encoding="utf-8") if path.exists() else ""


def check_public_freefall() -> None:
    # 1. Root public docs: only the single subtle attribution may use the Freefall brand.
    root_docs = ["README.md", "ARCHITECTURE.md", "CONTRIBUTING.md", "SECURITY.md", "BENCHMARKS.md"]
    brand_word = re.compile(r"\bFreefall\b")
    attribution = "Heffy began as a fork of Freefall by Walid Boulanouar (MIT)."
    for name in root_docs:
        path = ROOT / name
        if not path.exists():
            continue
        for i, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if brand_word.search(line):
                if name == "README.md" and line.strip() == attribution:
                    continue
                fail(f"{name}:{i}: unexpected Freefall brand mention: {line.strip()[:120]}")
    readme_lines = [l for l in read_public(ROOT / "README.md").splitlines() if l.strip()]
    if not readme_lines or readme_lines[-1].strip() != attribution:
        fail("README.md: the attribution line must be the very last line")
    # Internal build identifiers are allowed in README/translations.
    for rel in ["README.md", *[f"docs/i18n/README.{x}.md" for x in
                 ("ar", "de", "es", "fr", "hi", "ja", "ko", "pt-BR", "ru", "zh-CN")]]:
        path = ROOT / rel
        if not path.exists():
            continue
        for i, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            low = line.lower()
            if "freefall" in low and not brand_word.search(line):
                # lowercase matches must be technical identifiers
                stripped = re.sub(r"freefall-(?:app|windows|linux|protocol|client-core|client)\b", "", low)
                stripped = stripped.replace("src/freefall", "")
                if "freefall" in stripped and rel != "README.md":
                    fail(f"{rel}:{i}: unexpected lowercase freefall mention: {line.strip()[:120]}")
    ok("root docs: Freefall brand only in the single README attribution")

    # 2. Translations keep only crate names.
    for md in sorted((ROOT / "docs" / "i18n").glob("README.*.md")):
        if brand_word.search(md.read_text(encoding="utf-8")):
            fail(f"{md.relative_to(ROOT)}: still has the Freefall brand word")
    ok("translations: no Freefall brand mentions")

    # 3. Site HTML must be Freefall-free.
    site_files = [ROOT / "site" / "index.html", ROOT / "site" / "src" / "index.html",
                  *sorted((ROOT / "site" / "concepts").glob("*.html")),
                  *sorted((ROOT / "site" / "alternatives").glob("*.html"))]
    dirty = [p.relative_to(ROOT).as_posix() for p in site_files
             if "freefall" in p.read_text(encoding="utf-8").lower()]
    if dirty:
        fail(f"site still contains Freefall: {', '.join(dirty)}")
    else:
        ok("site/ HTML: no Freefall mentions")

    # 4. Legacy install.sh is clearly marked and has no old repository URL.
    sh = read_public(ROOT / "docs" / "install.sh")
    if "LEGACY" not in "\n".join(sh.splitlines()[:12]):
        fail("docs/install.sh: not clearly marked LEGACY at the top")
    for old in ("walidboulanouar/freefall", "arcticloud/freefall", "walidboulanouar.github.io/freefall"):
        if old in sh:
            fail(f"docs/install.sh: still contains old link {old}")
    ok("docs/install.sh: marked LEGACY, no old repo links")

    # 5. No old Freefall repo URLs anywhere on the user-facing surface.
    public_files = [ROOT / "README.md", ROOT / "ARCHITECTURE.md", ROOT / "CONTRIBUTING.md",
                    ROOT / "SECURITY.md", ROOT / "BENCHMARKS.md",
                    *sorted((ROOT / "docs").rglob("*.md")), ROOT / "docs" / "install.sh",
                    *sorted((ROOT / "site").rglob("*.html")),
                    *sorted((ROOT / "clients").glob("*README.md")),
                    ROOT / "clients" / "MONOREPO.md"]
    url_re = re.compile(r"(?:arcticloud/freefall|walidboulanouar/freefall|walidboulanouar\.github\.io/freefall)")
    for path in public_files:
        if not path.exists():
            continue
        for i, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if url_re.search(line) and "LEGACY" not in line:
                # docs/install.sh was checked above; allow its legacy comment header
                if path.name == "install.sh":
                    continue
                fail(f"{path.relative_to(ROOT)}:{i}: old Freefall URL: {line.strip()[:120]}")
    ok("public docs/site: no old arcticloud/freefall or walidboulanouar/freefall URLs")

    # 6. Required visuals and mermaid diagrams are present and referenced.
    readme = read_public(ROOT / "README.md")
    for asset in ("docs/assets/heffy-product.png", "docs/assets/heffy-demo.gif",
                  "docs/assets/heffy-architecture.png"):
        if asset not in readme:
            fail(f"README.md: missing visual {asset}")
        if not (ROOT / asset).is_file():
            fail(f"missing file {asset}")
    arch = read_public(ROOT / "ARCHITECTURE.md")
    if arch.count("```mermaid") < 3:
        fail("ARCHITECTURE.md: expected 3 Mermaid diagrams")
    for asset in ("docs/assets/heffy-architecture.png", "docs/assets/heffy-safety-flow.png",
                  "docs/assets/heffy-update-pipeline.png"):
        if asset not in arch:
            fail(f"ARCHITECTURE.md: missing diagram {asset}")
    ok("README + ARCHITECTURE: hero, GIF and 3 rendered/Mermaid diagrams referenced")


def main() -> int:
    check_md_assets()
    check_html_assets()
    check_site_build()
    check_public_freefall()
    if errors:
        print(f"\n{len(errors)} check(s) failed")
        return 1
    print("\nAll public branding checks passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
