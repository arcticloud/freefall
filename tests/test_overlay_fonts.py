"""The three open-licence faces of Settings > Appearance > Font ship with
their licences.

The overlay compiles them into heffy.exe (`clients/windows-app/src/overlay/
fonts.rs`, where a Rust test pins each file by SHA-256); the installer ships
the same files under fonts\\<family>\\ with OFL.txt, and the licences file
names them.
"""

import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FONTS = ROOT / "clients/windows-app/fonts"
PKG = ROOT / "clients/windows/packaging"
FONTS_RS = ROOT / "clients/windows-app/src/overlay/fonts.rs"

# family folder -> (file, SHA-256 of the file Google Fonts publishes)
PINNED = {
    "atkinson-hyperlegible": (
        "AtkinsonHyperlegibleNext-wght.ttf",
        "5a455d1cfa099b601ab70751bb9673e8fe1854dc4500c80e1a220d0d75e31745",
    ),
    "lexend": ("Lexend-wght.ttf", "3add53e641fbc81da64da4bb254285e2831b52b029527bc0714e2b9610832ee6"),
    "source-sans-3": ("SourceSans3-wght.ttf", "042fe2cc0b933e328410d7acbd0aa6a1873dca5aef81875f4bc214b08825c7b9"),
}


def text(p: Path) -> str:
    return p.read_text(encoding="utf-8").replace("\r\n", "\n")


def test_each_face_is_the_pinned_file_with_its_licence():
    rust = FONTS_RS.read_text(encoding="utf-8")
    for family, (name, digest) in PINNED.items():
        data = (FONTS / family / name).read_bytes()
        assert hashlib.sha256(data).hexdigest() == digest, name
        assert digest in rust and f'"{family}"' in rust and name in rust
        assert "SIL Open Font License, Version 1.1" in text(FONTS / family / "OFL.txt")
    # The folders the task and the pages agree on, nothing else at the top.
    assert sorted(p.name for p in FONTS.iterdir() if p.is_dir()) == sorted(PINNED)


def test_the_installer_ships_the_fonts_and_the_notices_name_them():
    script = text(PKG / "build-msi.ps1")
    assert '$FontRoot = Join-Path $Root "clients\\windows-app\\fonts"' in script
    assert 'foreach ($Family in @("atkinson-hyperlegible", "lexend", "source-sans-3"))' in script
    assert '(Join-Path $From "OFL.txt")' in script
    check = text(PKG / "check-msi.ps1")
    for family, (name, _) in PINNED.items():
        assert f'"fonts\\{family}\\OFL.txt"' in check
        assert f'"fonts\\{family}\\{name}"' in check
    notices = text(PKG / "THIRD-PARTY-NOTICES.txt")
    assert notices.isascii()
    section = notices.split("\n5. Fonts\n", 1)[1]
    assert "SIL Open Font License, Version 1.1" in section
    for face, family in [
        ("Atkinson Hyperlegible Next", "atkinson-hyperlegible"),
        ("Lexend", "lexend"),
        ("Source Sans 3", "source-sans-3"),
    ]:
        assert face in section and f"fonts\\{family}" in section
        # The copyright line of the face's own licence is in the notices.
        first = text(FONTS / family / "OFL.txt").split("\n", 1)[0]
        year_and_owner = re.match(r"Copyright [0-9-]+ (The [A-Za-z ]+ Authors|Adobe)", first)
        assert year_and_owner and year_and_owner.group(0) in section, first


def test_every_font_file_has_its_licence_next_to_it():
    """The pages' WOFF2 cuts (fonts/<family>/web) are modified versions of the
    faces: they carry the family's OFL.txt next to them, and the notices say
    heffy.exe holds these smaller cuts as well as the shipped files."""
    faces = [p for p in FONTS.rglob("*") if p.suffix.lower() in {".ttf", ".otf", ".woff", ".woff2"}]
    assert len(faces) == 6, faces
    for face in faces:
        licence = face.parent / "OFL.txt"
        assert licence.is_file(), f"{face.relative_to(FONTS)} has no OFL.txt next to it"
        family = face.relative_to(FONTS).parts[0]
        assert text(licence) == text(FONTS / family / "OFL.txt"), f"{licence} is the family's own licence"
    notices = text(PKG / "THIRD-PARTY-NOTICES.txt").split("\n5. Fonts\n", 1)[1]
    assert "smaller cuts" in notices and "WOFF2" in notices
    # The OFL reserves the name 'Source': the cut is renamed, and the notices say so.
    assert "WOFF2 cut of Source Sans 3" in notices and 'renamed "Heffy Sans Narrow"' in notices
