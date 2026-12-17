"""Writes index.html from src/index.html with the product name and site URL filled in.

The product name isn't decided yet: change NAME here (the only place it lives) and run
    python build.py
No other build step: the result is plain static files.
"""
import pathlib

NAME = "Heffy"
URL = "https://heffy.dev"
PREVIEW = True  # keeps search engines away from the preview; set False for the real launch

here = pathlib.Path(__file__).resolve().parent
src = (here / "src" / "index.html").read_text(encoding="utf-8")
(here / "index.html").write_text(src.replace("{{NAME}}", NAME).replace("{{URL}}", URL).replace("{{ROBOTS}}", '<meta name="robots" content="noindex">' if PREVIEW else ""), encoding="utf-8")
print("index.html written for", NAME)
