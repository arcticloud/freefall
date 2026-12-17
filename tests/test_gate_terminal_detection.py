"""What the gate counts as a terminal, and which `open` names reach a shell
(S1 review, F8, F9, F12).

The S1 list of terminal programs missed Windows Terminal Preview, the WSL
distro launchers, REPLs (python, node), ssh, Far, MobaXterm with a version in
its name, editors with a terminal panel (Code, Cursor, JetBrains) and the
console titles an older client reports ("Command Prompt", the Russian title,
"MINGW64:/c/x"). A program name spelled with ".exe.", fullwidth letters or a
zero-width character slipped past. A field named like a browser's address
bar was exempt in any program. And a terminal word in a page field ("SSH
key", "Search (Cmd+K)") or in dialog text ("#terminal-help") made a sticky
terminal question. `open` missed "WindowsTerminal", "CommandPrompt", spaced,
localized and REPL names, and split "cmd /c calc" on its slash."""

import asyncio

import pytest
from brain_host import as_brain_host

from freefall.commands import parse_line
from freefall.decide.fake import FakeDecider
from freefall.safety.gate import SafetyGate, opens_shell, terminal_of


@pytest.fixture(autouse=True)
def _host(monkeypatch):
    as_brain_host(monkeypatch, "windows")


def gate(**kw) -> SafetyGate:
    return SafetyGate(FakeDecider({"risk": 0}), platform="windows", **kw)


def one(raw, confirmations=True, **kw):
    g = gate(confirmations=confirmations)
    cmd = parse_line(raw)

    async def go():
        return await g.finalize(cmd, await g.assess(cmd, **kw))

    return asyncio.run(go())


MISSED_PROGRAMS = [
    "WindowsTerminalPreview.exe",
    "ubuntu.exe",
    "ubuntu2404.exe",
    "debian.exe",
    "kali.exe",
    "nu.exe",
    "fish",
    "xonsh.exe",
    "elvish.exe",
    "python.exe",
    "python3.13.exe",
    "py.exe",
    "node.exe",
    "ruby.exe",
    "irb",
    "ssh.exe",
    "telnet.exe",
    "ftp.exe",
    "sftp.exe",
    "plink.exe",
    "sqlcmd.exe",
    "psql.exe",
    "mysql.exe",
    "mongosh.exe",
    "sqlite3.exe",
    "redis-cli.exe",
    "far.exe",
    "mc.exe",
    "TOTALCMD64.EXE",
    "diskpart.exe",
    "netsh.exe",
    "wmic.exe",
    "nslookup.exe",
    "git-bash.exe",
    "git-cmd.exe",
    "busybox.exe",
    "clink.exe",
    "tcc.exe",
    "yori.exe",
    "putty64.exe",
    "PuTTYNG.exe",
    "SuperPutty.exe",
    "mRemoteNG.exe",
    "MobaXterm_Personal_24.2.exe",
    "WindTerm.exe",
    "Wave.exe",
    "extraterm.exe",
    "contour.exe",
    "xterm",
    "SecureCRT.exe",
    "Xshell.exe",
    "rterm.exe",
    "julia.exe",
    "ghci.exe",
    "lua.exe",
    "deno.exe",
    "bun.exe",
    "docker.exe",
    "kubectl.exe",
    "az.exe",
    "gh.exe",
    "vim.exe",
    "nvim.exe",
    "claude.exe",
    "codex.exe",
    # spellings
    "cmd.exe.",
    "cmd.com",
    "cmd.exe.exe",
    "CMD~1.EXE",
    "ｃｍｄ.exe",
    "c\u200bmd.exe",
    " PowerShell.EXE ",
]


@pytest.mark.parametrize("program", MISSED_PROGRAMS)
def test_a_listed_shell_repl_or_remote_session_is_a_terminal(program):
    el = {"role": "document", "title": "Text Area", "program": program}
    assert terminal_of(el), program
    v = one("press return", confirmations=False, targets=[el])
    assert v.action == "confirm" and v.terminal, (program, v)


@pytest.mark.parametrize(
    "program", ["Code.exe", "Cursor.exe", "Windsurf.exe", "idea64.exe", "pycharm64.exe", "devenv.exe"]
)
def test_an_editors_terminal_panel_is_a_terminal_and_its_editor_is_not(program):
    panel = {"role": "field", "title": "Terminal 1, pwsh", "program": program}
    russian = {"role": "field", "title": "Терминал 1, pwsh", "program": program}
    editor = {"role": "document", "title": "Editor content; main.py", "program": program}
    assert terminal_of(panel) and terminal_of(russian), program
    assert not terminal_of(editor), program


TITLES = [
    "Command Prompt",
    "Administrator: Command Prompt",
    "Командная строка",
    "Администратор: Командная строка",
    "Eingabeaufforderung",
    "Invite de commandes",
    "Símbolo del sistema",
    "Ubuntu",
    "user@host: ~",
    "MINGW64:/c/x",
    "MSYS2",
    "Anaconda Prompt",
    "Python 3.13 (64-bit)",
    "node",
    "Far 3.0",
    "nu",
    "REPL",
    "Immediate Window",
    "Терминал",
    "Консоль отладки",
]


@pytest.mark.parametrize("title", TITLES)
def test_a_console_title_without_a_program_is_a_terminal(title):
    el = {"role": "text", "title": title}
    assert terminal_of(el), title
    v = one("press return", confirmations=False, targets=[el])
    assert v.action == "confirm" and v.terminal, (title, v)


FALSE_POSITIVES = [
    {"role": "field", "title": "Terminal input", "program": "msedge.exe"},
    {"role": "document", "title": "Shell scripts for the backup - Notes", "program": "notepad.exe"},
    {"role": "field", "title": "SSH key", "program": "chrome.exe"},
    {"role": "field", "title": "Console filter", "program": "chrome.exe"},
    {"role": "field", "title": "Search Bash documentation", "program": "chrome.exe"},
    {"role": "field", "title": "TTY number", "program": "chrome.exe"},
    {"role": "field", "title": "Search (Cmd+K)", "program": "chrome.exe"},
    {"role": "field", "title": "Search", "dialog": "Sign in to your Xbox console", "program": "chrome.exe"},
    {"role": "field", "title": "Message", "dialog": "#terminal-help", "program": "slack.exe"},
]


@pytest.mark.parametrize("el", FALSE_POSITIVES, ids=[f["title"] for f in FALSE_POSITIVES])
def test_a_terminal_word_in_an_app_field_or_dialog_is_not_a_terminal(el):
    assert not terminal_of(el), el
    v = one("press return", confirmations=False, targets=[el])
    assert not v.terminal, (el, v)


@pytest.mark.parametrize("program", ["Code.exe", "far.exe", "unknown-tool.exe", "explorer.exe"])
def test_an_address_bar_name_is_exempt_only_in_a_browser(program):
    el = {"role": "field", "title": "Address and search bar", "program": program}
    v = one("press return", targets=[el])
    assert v.action == "confirm", (program, v)
    browser = {"role": "field", "title": "Address and search bar", "program": "msedge.exe"}
    assert one("press return", targets=[browser]).action == "allow"


OPEN_NAMES = [
    "WindowsTerminal",
    "WindowsPowerShell",
    "CommandPrompt",
    "Command-Prompt",
    "Windows Power Shell",
    "Windows Power-Shell",
    "Term inal",
    "RegistryEditor",
    "Registry-Editor",
    "TaskScheduler",
    "GitBash",
    "Git-Bash",
    "PowerShell7(x64)",
    "powershell7x64",
    "WindowsPowerShellISE",
    "ComputerManagement",
    "WindowsSecurity",
    "Windows  Terminal",
    "Командная строка",
    "Терминал",
    "Выполнить",
    "Редактор реестра",
    "Планировщик заданий",
    "Службы",
    "Управление компьютером",
    "Конфигурация системы",
    "Безопасность Windows",
    "Средства Windows",
    "Eingabeaufforderung",
    "Ausführen",
    "Invite de commandes",
    "Símbolo del sistema",
    "Anaconda Prompt",
    "Miniforge Prompt",
    "MINGW64",
    "MSYS2 UCRT64",
    "Cygwin64 Terminal",
    "Far Manager",
    "Nushell",
    "ssh",
    "OpenSSH",
    "telnet",
    "Windows Subsystem for Linux",
    "Fedora",
    "SecureCRT",
    "Xshell",
    "Tera Term",
    "Termius",
    "IPython",
    "Julia",
    "psql",
    "SQL Shell (psql)",
    "MySQL Shell",
    "mongosh",
    "AutoHotkey",
    "PowerToys Run",
    "Flow Launcher",
    "Task Manager",
    "cmd /c calc",
    "wt.exe -- cmd /k x",
]


@pytest.mark.parametrize("name", OPEN_NAMES)
def test_open_of_a_shell_by_any_spelling_asks(name):
    assert opens_shell(name), name


@pytest.mark.parametrize(
    "name", ["Notepad", "Calculator", "Chrome", "Excel", "Word", "Spotify", "https://example.com/cmd"]
)
def test_open_of_an_ordinary_app_does_not_ask(name):
    assert not opens_shell(name), name
