"""Puts the llama.cpp runner for "Keep it on this PC" into the install folder.

build-msi.ps1 runs this with the brain's own Python while it stages the
package: the release zip is downloaded from llama.cpp's GitHub page, hashed
against the pin in src/freefall/local_vision.py, and only the files that pin
lists are unpacked (each one hashed again) into <stage>\brain\runner. The
installer then puts them in Program Files, where only administrators can
change them: the brain checks them at every start (local_vision.hold) but
never downloads a program itself in an installed Heffy.

    python -I -B stage-runner.py --out <stage>\brain\runner --cache <folder for the zip>
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path


def stage(out: Path, cache: Path, client=None) -> list[str]:
    """Download (or take from `cache`) the pinned archive and unpack the
    pinned files into `out`. Returns the names unpacked."""
    from freefall import local_vision as lv

    cache.mkdir(parents=True, exist_ok=True)
    out.parent.mkdir(parents=True, exist_ok=True)
    archive = cache / lv.RUNNER.archive.name
    own = client is None
    http = client or lv.download_client()
    try:
        lv.fetch(http, lv.RUNNER.archive, archive)
    finally:
        if own:
            http.close()
    lv._extract(archive, out)
    names = sorted(p.name for p in out.iterdir())
    if names != sorted(lv.RUNNER.files):
        raise SystemExit(f"the runner folder holds {names}, not the pinned files")
    return names


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--cache", type=Path, required=True)
    args = ap.parse_args(argv)
    names = stage(args.out, args.cache)
    print(f"runner: {len(names)} pinned files in {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
