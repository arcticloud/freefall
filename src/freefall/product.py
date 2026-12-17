"""The product name people read in the brain's messages.

The brain is Freefall's. An app built on it (Heffy on macOS and Windows)
puts its own name in FREEFALL_PRODUCT_NAME when it starts the brain, so the
lines that reach its user (a confirmation's detail, an error, a stop reason)
name the app they use. Without it, and for a brain started by hand, the name
is Freefall. Prompts to the model keep their own wording.
"""

from __future__ import annotations

import os
import re

ENV = "FREEFALL_PRODUCT_NAME"
DEFAULT = "Freefall"
# The macOS menu bar app in this repo ships as Heffy.app (bundle id
# dev.heffy.app): `freefall doctor` names it when it reads that app's settings.
MAC_APP = "Heffy"

# A short plain name: it goes into sentences, never anything that reads as markup or a path.
_PLAIN = re.compile(r"[A-Za-z][A-Za-z0-9 .-]{0,23}")


def name() -> str:
    """The name to show: the app's, when it gave a plain one, else Freefall."""
    raw = (os.environ.get(ENV) or "").strip()
    return raw if _PLAIN.fullmatch(raw) else DEFAULT
