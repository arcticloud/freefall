"""An app keeps its brain's data apart from another app's: Heffy for macOS
starts its brain with `serve --data-dir`, and reads per-app notes with
`notes --data-dir`, so an upstream Freefall.app on the same Mac never shares
notes, the model catalog or the ChatGPT working folder with it. The flag is
on the app's command line, which an app-started brain trusts; the
environment's FREEFALL_DATA_DIR is not (N11)."""

from __future__ import annotations

import json
import os
from pathlib import Path

import pytest

from freefall import cli, config

TOKEN = "a" * 64


@pytest.fixture
def isolated(monkeypatch, tmp_path):
    absent = tmp_path / "absent.toml"
    monkeypatch.setattr(config, "CWD_CONFIG", absent)
    monkeypatch.setattr(config, "CONFIG_PATHS", [absent])
    for name in list(os.environ):
        if name.upper().startswith("FREEFALL_"):
            monkeypatch.delenv(name)
    return tmp_path


def test_serve_takes_the_data_dir_from_the_app_command_line(isolated, monkeypatch):
    mine = isolated / "Heffy" / "brain"
    args = cli.build_parser().parse_args(["serve", "--provider", "fake:demo", "--data-dir", str(mine)])
    monkeypatch.setenv("FREEFALL_DATA_DIR", str(isolated / "planted"))  # dropped in an app-owned brain
    cfg = cli._config_from_args(args, app_owned=True)
    assert cfg.data_dir == str(mine)


def test_without_the_flag_an_app_owned_brain_ignores_the_environment(isolated, monkeypatch):
    args = cli.build_parser().parse_args(["serve", "--provider", "fake:demo"])
    monkeypatch.setenv("FREEFALL_DATA_DIR", str(isolated / "planted"))
    cfg = cli._config_from_args(args, app_owned=True)
    assert cfg.data_dir == str(Path.home() / ".freefall")


def test_every_store_follows_the_data_dir(isolated, monkeypatch):
    from freefall import catalog
    from freefall.app_notes import AppNotes
    from freefall.providers import chatgpt

    mine = isolated / "brain"
    args = cli.build_parser().parse_args(["serve", "--data-dir", str(mine)])
    cfg = cli._config_from_args(args, app_owned=True)
    assert AppNotes.in_data_dir(cfg.data_dir).path == mine / "app-notes.json"
    assert catalog.cache_path(cfg, "openrouter").parent == mine / "catalog"
    monkeypatch.setattr(chatgpt, "find_codex", lambda _config: "codex")  # no CLI is looked for or run
    assert Path(chatgpt.create("gpt-6-luna", cfg).workdir) == mine / "chatgpt-workdir"


def test_notes_live_in_the_data_dir_the_app_names(isolated, capsys):
    mine = isolated / "Heffy" / "brain"
    assert cli.main(["notes", "--json", "--data-dir", str(mine), "add", "Mail", "Sign emails with Best"]) == 0
    capsys.readouterr()
    assert (mine / "app-notes.json").is_file()
    assert not (isolated / ".freefall" / "app-notes.json").exists()
    assert cli.main(["notes", "--json", "--data-dir", str(mine), "list"]) == 0
    answer = json.loads(capsys.readouterr().out)
    assert answer["ok"] and "Mail" in answer["apps"]
