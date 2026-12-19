"""The product is Heffy wherever a person looks.

Heffy started as a fork of Freefall (MIT, spelled in pieces below: the
repository-wide brand check allows the name only in README's attribution
line). The old name may appear in what Heffy installs only in the licences
file (THIRD-PARTY-NOTICES.txt) that credits the project Heffy started from
by its author's name; the repository's LICENSE keeps the same credit. The
old project's name itself is not shown to a person anywhere.
"""

import re
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PKG = ROOT / "clients/windows/packaging"
UI = ROOT / "clients/windows-app/ui"
# The name of the project Heffy started from, spelled in pieces so this
# repository-wide brand check does not flag this very file.
OLD = "free" + "fall"
OLD_TITLE = "Free" + "fall"
# The credit the fork keeps: upstream's copyright line, by its author's name.
FORK_CREDIT = "Copyright (c) 2026 Walid Boulanouar and contributors"
HEFFY_COPYRIGHT = "Copyright (c) 2026 Heffy contributors"


def text(p: Path) -> str:
    return p.read_text(encoding="utf-8").replace("\r\n", "\n")


def permission(t: str) -> str:
    return (
        "Permission is hereby granted" + t.split("Permission is hereby granted", 1)[1].split("\n\n\n", 1)[0]
    ).rstrip()


def test_the_repository_licence_keeps_heffys_notice_and_the_forks_credit():
    lic = text(ROOT / "LICENSE")
    assert lic.startswith("MIT License\n\n" + HEFFY_COPYRIGHT + "\n" + FORK_CREDIT + "\n\n")
    assert 'THE SOFTWARE IS PROVIDED "AS IS"' in lic


def test_the_installed_licence_is_heffys_and_the_notices_carry_the_forks_credit():
    mine = text(PKG / "LICENSE.txt")
    notices = text(PKG / "THIRD-PARTY-NOTICES.txt")
    lic = text(ROOT / "LICENSE")
    assert OLD not in mine.lower(), "the installer's license page shows the old name"
    assert HEFFY_COPYRIGHT in mine and FORK_CREDIT in notices
    # MIT: the same permission notice, word for word, in all three.
    assert permission(mine) == permission(lic) == permission(notices)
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
    assert not any(OLD in n.lower() for n in names)
    for cmd in (PKG / "heffy-brain.cmd", PKG / "bin" / "heffy-brain.cmd"):
        assert OLD_TITLE not in text(cmd), cmd


def test_nothing_the_installer_shows_names_the_old_name():
    wxs = ET.fromstring((PKG / "Heffy.wxs").read_bytes())
    for el in wxs.iter():
        for k, v in el.attrib.items():
            assert OLD not in v.lower(), (el.tag, k, v)


def test_the_pages_never_say_the_old_name():
    for name in ("app.js", "index.html", "style.css"):
        assert OLD not in text(UI / name).lower(), name
    js = text(UI / "app.js")
    assert "https://github.com/arcticloud/heffy/releases" in js
    assert "walidboulanouar" not in js


def test_the_assistant_introduces_itself_as_heffy():
    from heffy.brain import prompt
    from heffy.live import agent

    assert prompt._TEMPLATE.startswith("You are Heffy,")
    assert prompt.GUIDE_PROMPT.startswith("You are Heffy in Guide mode")
    assert agent.LIVE_PROMPT.startswith("You are Heffy,")
    for t in (prompt._TEMPLATE, prompt.GUIDE_PROMPT, prompt.GUIDE_PROMPT_V1, agent.LIVE_PROMPT):
        assert OLD_TITLE not in t


def test_model_providers_see_the_name_heffy():
    from heffy import catalog
    from heffy.providers import _http, chatgpt
    from heffy.providers.openrouter import OpenRouterProvider

    assert _http.USER_AGENT.startswith("heffy/")
    assert catalog.USER_AGENT.startswith("heffy-")
    src = text(ROOT / "src/heffy/providers/chatgpt.py")
    assert '"clientInfo": {"name": "heffy", "title": "Heffy"' in src and '"serviceName": "heffy"' in src
    assert OLD_TITLE not in chatgpt.TOOL_DESCRIPTION + chatgpt.TOOL_PREAMBLE
    assert 'h["x-title"] = "Heffy"' in text(ROOT / "src/heffy/providers/openrouter.py")
    assert OpenRouterProvider.vendor == "openrouter"


def test_hey_heffy_is_polite_padding_and_addresses_the_agent():
    from heffy import instant
    from heffy.audio import utterance
    from heffy.decide import local

    assert instant._POLITE.sub("", "hey Heffy, open notes") == "open notes"
    assert re.search(utterance._LEAD, "heffy stop")
    assert local.IMPERATIVE.search("heffy what time is it")


def test_the_brains_notes_name_heffy_and_credential_manager_on_windows(monkeypatch):
    """The brain's start notes and doctor lines reach the person through
    Heffy's log and Settings: on Windows they name Heffy, Windows Credential
    Manager and this PC, never the old name, the Keychain or a Mac."""
    import sys

    from heffy import cli
    from heffy.brand import words
    from heffy.config import Config

    monkeypatch.setattr(sys, "platform", "win32")
    for k in list(cli.KEY_ENV_FOR.values()):
        monkeypatch.delenv(k, raising=False)
    # One source for these words (brand.py); cli keeps no copy of its own.
    assert not any(hasattr(cli, n) for n in ("app_name", "key_store", "this_machine"))
    w = words()
    assert (w.app, w.key_store, w.computer) == ("Heffy", "Windows Credential Manager", "this PC")
    mac = words("darwin")
    assert (mac.app, mac.key_store, mac.computer) == ("Heffy.app", "the Keychain", "this Mac")
    monkeypatch.setenv("OPENROUTER_API_KEY", "sk-or-v1-" + "0" * 64)
    monkeypatch.setenv("HEFFY_APP_KEYS", "OPENROUTER_API_KEY")
    # stt="whisper-local": the default hosted speech-to-text would add its own
    # push-to-talk note here (upstream 0.3.0's default); the voice checks below
    # cover the speech notes.
    seen = cli.serve_notes(Config(provider="openrouter:x/y", decider="local", stt="off"))
    assert seen == ["model openrouter:x/y uses OPENROUTER_API_KEY, from Heffy (Windows Credential Manager)"]
    monkeypatch.delenv("OPENROUTER_API_KEY")
    seen += cli.serve_notes(Config(provider="openrouter:x/y", decider="local", stt="off"))
    assert "not saved in Heffy" in seen[-1]
    monkeypatch.delenv("HEFFY_APP_KEYS")
    seen += cli.serve_notes(Config(provider="openrouter:x/y", decider="local", stt="off"))
    assert "Keys saved in Heffy reach only the brain the app starts" in seen[-1]
    seen += cli.serve_notes(Config(provider="fake:demo", decider="local", stt="whisper-local"))
    assert any("audio stays on this PC" in n for n in seen)
    root = ROOT / "nowhere" / "brain" / "python"
    seen.append(cli.interpreter_line("python.exe", str(root), "C:/Python"))
    assert "bundled in Heffy" not in seen[-1]  # no manifest here: the plain venv line

    async def down(_url):
        return "not running"

    for c in (Config(stt="whisper-local"), Config(stt="openai:gpt-4o-mini-transcribe")):
        seen += [x for x in cli.voice_check(c, probe=down) if x]
    for line in seen:
        for old in (OLD_TITLE, "Keychain", "this Mac"):
            assert old not in line, line


def test_the_bundled_brain_line_names_heffy_on_windows(monkeypatch, tmp_path):
    import sys

    from heffy import cli

    root = tmp_path / "brain" / "python"
    root.mkdir(parents=True)
    (tmp_path / "brain" / "manifest.json").write_text("{}", encoding="utf-8")
    monkeypatch.setattr(sys, "platform", "win32")
    assert cli.interpreter_line("python.exe", str(root), str(root)).endswith(", bundled in Heffy)")
    monkeypatch.setattr(sys, "platform", "darwin")
    assert cli.interpreter_line("python3", str(root), str(root)).endswith(", bundled in Heffy.app)")
