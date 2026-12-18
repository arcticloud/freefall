"""The product's name and each platform's own nouns, in one place.

Every sentence the brain writes for a person (notes in the app's log, errors
under a failed request, check and doctor output, `--help`) names the app,
the place keys are kept, the installer, the computer and the command that
starts a brain through `words()`, never by hand. On Windows the product is
Heffy: its keys are in Windows Credential Manager, it comes from the
installer, and a person pastes a key in Settings > Models. The macOS app
that this project started from is still Freefall.app, with the Keychain and
Freefall.dmg, so a macOS build keeps those words; they live only in the
table below (tests/test_brand_texts.py checks that no other module spells
them out and that no text a Windows user can meet contains them).

Identifiers stay as they are until the code itself is renamed: the
`freefall` package (so `python -m freefall.cli` in a command line), the
`FREEFALL_*` variables and the protocol's labels.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass

NAME = "Heffy"


@dataclass(frozen=True)
class Words:
    app: str  # the app a person installed and opens
    key_store: str  # where that app keeps the provider keys
    installer: str  # what a person installed the app from
    models: str  # where in the app a person pastes a key or picks a model
    computer: str  # "this Mac", "this PC"
    serve: str  # the command that starts a brain by hand in a terminal
    cli: str  # the brain's other commands (doctor, notes, models, ...)
    other_model: str  # the last choice in a model list: type another name
    recommended_model: str  # marks the model Heffy suggests


WINDOWS = Words(
    app=NAME,
    key_store="Windows Credential Manager",
    installer="the Heffy installer for Windows",
    models="Settings > Models",
    computer="this PC",
    serve="heffy-brain.cmd",
    cli="python -m freefall.cli",
    other_model="Other…",
    recommended_model="Recommended",
)
MACOS = Words(
    app="Freefall.app",
    key_store="the Keychain",
    installer="Freefall.dmg",
    models="Freefall > Settings > Models",
    computer="this Mac",
    serve="freefall serve",
    cli="freefall",
    other_model="Other…",
    recommended_model="Recommended",
)
OTHER = Words(
    app="the app",
    key_store="the app's key store",
    installer="the release package",
    models="Settings > Models",
    computer="this computer",
    serve="freefall serve",
    cli="freefall",
    other_model="Other…",
    recommended_model="Recommended",
)


def words(platform: str | None = None) -> Words:
    """The words for `platform` (default: the one this brain runs on, read
    at call time)."""
    p = sys.platform if platform is None else platform
    if p == "win32":
        return WINDOWS
    if p == "darwin":
        return MACOS
    return OTHER


def sentence(phrase: str) -> str:
    """`phrase` at the start of a sentence: its first letter upper case, the
    rest (product names included) as written."""
    return phrase[:1].upper() + phrase[1:]


def preview_only(language: str | None, request: str) -> str:
    """The outcome of a preview, in Russian or English."""
    if re.split(r"[-_]", (language or "").lower())[0] == "ru" or re.search(r"[А-Яа-яЁё]", request):
        return "Я только показал, ничего не делал."
    return "I only showed what I would do. I did not take any action."
