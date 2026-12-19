"""Checks the static site. There is no build step: site/index.html is committed as-is."""
import pathlib

HERE = pathlib.Path(__file__).resolve().parent
html = (HERE / "index.html").read_text(encoding="utf-8")
if "{{" in html:
    raise SystemExit("site/index.html has template placeholders")
print("site/index.html is static and ready")
