"""The risk question names running a command, installing software and
changing security or system settings as high risk (S1, second security pass).

It said opening and everything else was low, so a decider that followed it
scored a shell line typed into a terminal 0. The offline decider reads the
action and the task, not the question, so its scores do not move."""

from freefall.decide import base as q
from freefall.decide.local import risk_level


def test_the_risk_question_names_commands_installs_and_settings_as_high():
    text = q.risk(5).instructions
    for words in ("running a command", "terminal", "Run box", "installing software", "security or system settings"):
        assert words in text, words
    assert "opening an app" in text and "typing into ordinary fields" in text


def test_the_offline_scoring_is_unchanged_for_ordinary_lines():
    # The offline decider scores the action and task text, not the question:
    # ordinary typing and opening an app stay low.
    for text in (
        'Proposed action: type "hello world"',
        'Proposed action: open "Notepad"',
        "Proposed action: press return",
    ):
        assert risk_level(text) == 0.0, text
