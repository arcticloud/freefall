"""What a running brain says about itself, for `doctor --json` (op "health").

Read only: the model it plans with and whether that model's key reached it
(present or missing, never the key), the speech model and whether it can run,
the input mode and the safety switches. Nothing here changes a setting, and
nothing names a key's value or where it came from.
"""

from __future__ import annotations

from . import __version__
from .config import split_spec


def key_state(cfg, spec: str) -> str:
    """"not_needed", "present" or "missing" for the key `spec` runs on."""
    from .cli import _key_vendor

    vendor = _key_vendor(spec)
    if vendor is None:
        return "not_needed"
    return "present" if cfg.api_key(vendor) is not None else "missing"


def speech_state(cfg) -> dict:
    """{"stt", "where", "ready", "problem"}: where the audio goes and whether
    speech-to-text can run now. Sends no audio."""
    from .audio import local_speech

    spec = cfg.stt or "off"
    vendor, _ = split_spec(spec)
    if vendor == "off":
        return {"stt": spec, "where": "off", "ready": False, "problem": None}
    if vendor == "fake":
        return {"stt": spec, "where": "scripted", "ready": True, "problem": None}
    if local_speech.is_local(spec):
        problem = local_speech.problem(spec)
        return {"stt": spec, "where": "device", "ready": problem is None, "problem": problem}
    key = key_state(cfg, spec)
    problem = "The speech service's key did not reach the brain." if key == "missing" else None
    return {"stt": spec, "where": "hosted", "ready": key != "missing", "problem": problem}


def brain_health(session) -> dict:
    cfg = session.cfg
    return {
        "version": __version__,
        "provider": cfg.provider,
        "provider_key": key_state(cfg, cfg.provider),
        "speech": speech_state(cfg),
        "mode": session.mode,
        "modes": sorted(session.modes),
        "confirmations": bool(session.confirmations),
        "drive_consent": bool(session.consent),
    }
