"""The product is Heffy wherever a person looks.

Heffy started as a fork of Freefall (MIT). Its name may appear in what
Heffy installs only in the licences file (THIRD-PARTY-NOTICES.txt), which
must carry Freefall's copyright and permission notice; the repository's
LICENSE keeps it too. Source identifiers (the `freefall` package, the
`freefall-*` crates, `FREEFALL_*` variables) are renamed later, in one
mechanical step.
"""

import re
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PKG = ROOT / "clients/windows/packaging"
UI = ROOT / "clients/windows-app/ui"
FREEFALL_COPYRIGHT = "Copyright (c) 2026 Freefall contributors"


def text(p: Path) -> str:
    return p.read_text(encoding="utf-8").replace("\r\n", "\n")


def permission(t: str) -> str:
    return (
        "Permission is hereby granted" + t.split("Permission is hereby granted", 1)[1].split("\n\n\n", 1)[0]
    ).rstrip()


def test_the_repository_licence_keeps_freefalls_notice_and_adds_heffys():
    lic = text(ROOT / "LICENSE")
    assert lic.startswith("MIT License\n\nCopyright (c) 2026 Heffy contributors\n" + FREEFALL_COPYRIGHT + "\n\n")
    assert 'THE SOFTWARE IS PROVIDED "AS IS"' in lic


def test_the_installed_licence_is_heffys_and_the_notices_carry_freefalls():
    mine = text(PKG / "LICENSE.txt")
    notices = text(PKG / "THIRD-PARTY-NOTICES.txt")
    lic = text(ROOT / "LICENSE")
    assert "freefall" not in mine.lower(), "the installer's license page shows Heffy's licence"
    assert "Copyright (c) 2026 Heffy contributors" in mine
    # MIT: the same permission notice, word for word, in all three.
    assert permission(mine) == permission(lic) == permission(notices.split(FREEFALL_COPYRIGHT, 1)[1])
    assert FREEFALL_COPYRIGHT in notices
    assert "https://github.com/walidboulanouar/freefall" in notices
    assert "LICENSE.txt" in notices and "brain\\python\\LICENSE.txt" in notices
    for p in (PKG / "LICENSE.txt", PKG / "THIRD-PARTY-NOTICES.txt"):
        assert p.read_bytes().isascii(), p.name


def test_the_build_stages_both_licence_files_and_refuses_the_old_name():
    script = text(PKG / "build-msi.ps1")
    assert 'foreach ($Text in @("LICENSE.txt", "THIRD-PARTY-NOTICES.txt"))' in script
    assert '$LicenseText = [IO.File]::ReadAllText((Join-Path $Here "LICENSE.txt"))' in script
    assert 'throw "the package shows the old name (see above)"' in script
    assert 'Where-Object { $_.Name -ne "THIRD-PARTY-NOTICES.txt" }' in script
    check = text(PKG / "check-msi.ps1")
    assert '"LICENSE.txt", "THIRD-PARTY-NOTICES.txt"' in check
    assert 'throw "installed under the old name:' in check


def test_the_app_opens_the_installed_notices_by_their_name():
    page = text(ROOT / "clients/windows-app/src/ui/page.rs")
    assert 'pub const LICENCES_NAME: &str = "THIRD-PARTY-NOTICES.txt";' in page
    assert (PKG / "THIRD-PARTY-NOTICES.txt").is_file()
    assert "https://github.com/arcticloud/heffy/blob/main/clients/windows/packaging/THIRD-PARTY-NOTICES.txt" in page
    js = text(UI / "app.js")
    assert "send({ type: 'ui_open_licences' })" in js
    assert "'Open-source licences'" in js


def test_the_installed_files_have_heffys_names():
    names = {p.name for p in PKG.rglob("*") if p.is_file()}
    assert {"heffy-brain.cmd", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt"} <= names
    assert not any("freefall" in n.lower() for n in names)
    for cmd in (PKG / "heffy-brain.cmd", PKG / "bin" / "heffy-brain.cmd"):
        assert "Freefall" not in text(cmd), cmd


def test_nothing_the_installer_shows_names_freefall():
    wxs = ET.fromstring((PKG / "Heffy.wxs").read_bytes())
    for el in wxs.iter():
        for k, v in el.attrib.items():
            assert "freefall" not in v.lower(), (el.tag, k, v)


def test_the_pages_never_say_freefall():
    for name in ("app.js", "index.html", "style.css"):
        assert "freefall" not in text(UI / name).lower(), name
    js = text(UI / "app.js")
    assert "https://github.com/arcticloud/heffy/releases" in js
    assert "walidboulanouar" not in js


def test_the_assistant_introduces_itself_as_heffy():
    from freefall.brain import prompt
    from freefall.live import agent

    assert prompt._TEMPLATE.startswith("You are Heffy,")
    assert prompt.GUIDE_PROMPT.startswith("You are Heffy in Guide mode")
    assert agent.LIVE_PROMPT.startswith("You are Heffy,")
    for t in (prompt._TEMPLATE, prompt.GUIDE_PROMPT, prompt.GUIDE_PROMPT_V1, agent.LIVE_PROMPT):
        assert "Freefall" not in t


def test_model_providers_see_the_name_heffy():
    from freefall import catalog
    from freefall.providers import _http, chatgpt
    from freefall.providers.openrouter import OpenRouterProvider

    assert _http.USER_AGENT.startswith("heffy/")
    assert catalog.USER_AGENT.startswith("heffy-")
    src = text(ROOT / "src/freefall/providers/chatgpt.py")
    assert '"clientInfo": {"name": "heffy", "title": "Heffy"' in src and '"serviceName": "heffy"' in src
    assert "Freefall" not in chatgpt.TOOL_DESCRIPTION + chatgpt.TOOL_PREAMBLE
    assert 'h["x-title"] = "Heffy"' in text(ROOT / "src/freefall/providers/openrouter.py")
    assert OpenRouterProvider.vendor == "openrouter"


def test_hey_heffy_is_polite_padding_and_addresses_the_agent():
    from freefall import instant
    from freefall.audio import utterance
    from freefall.decide import local

    assert instant._POLITE.sub("", "hey Heffy, open notes") == "open notes"
    assert re.search(utterance._LEAD, "heffy stop")
    assert local.IMPERATIVE.search("heffy what time is it")
