"""Acting tools and the acting-first instruction for Drive mode.

In Drive the planner sends these tools with every request. The model does the
task by calling them; plain text is kept for an answer to a question the user
asked, and a question back to the user keeps the conversation going.
"""

from __future__ import annotations

import re

from ..types import ToolSpec

_COORD = "Screenshot pixel coordinate (origin top-left)."


def _schema(properties: dict, required: list[str] | None = None) -> dict:
    return {"type": "object", "properties": properties, "required": required or []}


# One tool per common command plus `act` for the rest of the grammar and
# `ask_user` for a question back to the person. Argument names and order match
# the command line grammar (heffy.commands).
ACTING_TOOLS: tuple[ToolSpec, ...] = (
    ToolSpec(
        "click",
        "Click on the screen at X Y.",
        _schema({"x": {"type": "integer", "description": _COORD}, "y": {"type": "integer"}}, ["x", "y"]),
    ),
    ToolSpec(
        "double",
        "Double-click on the screen at X Y.",
        _schema({"x": {"type": "integer", "description": _COORD}, "y": {"type": "integer"}}, ["x", "y"]),
    ),
    ToolSpec(
        "move",
        "Move the mouse pointer to X Y.",
        _schema({"x": {"type": "integer", "description": _COORD}, "y": {"type": "integer"}}, ["x", "y"]),
    ),
    ToolSpec(
        "drag",
        "Drag from X1 Y1 to X2 Y2.",
        _schema(
            {
                "x1": {"type": "integer", "description": _COORD},
                "y1": {"type": "integer"},
                "x2": {"type": "integer"},
                "y2": {"type": "integer"},
            },
            ["x1", "y1", "x2", "y2"],
        ),
    ),
    ToolSpec(
        "scroll",
        "Scroll at X Y by DX DY pixels (DY > 0 scrolls down).",
        _schema(
            {
                "x": {"type": "integer", "description": _COORD},
                "y": {"type": "integer"},
                "dx": {"type": "integer"},
                "dy": {"type": "integer"},
            },
            ["x", "y", "dx", "dy"],
        ),
    ),
    ToolSpec(
        "type",
        "Type text into the focused field (\\n for a new line).",
        _schema({"text": {"type": "string"}}, ["text"]),
    ),
    ToolSpec(
        "press",
        "Press one key or a chord such as ctrl+l, ctrl+shift+t or return.",
        _schema({"keys": {"type": "string"}}, ["keys"]),
    ),
    ToolSpec(
        "open",
        "Open an app, a folder or a web link by name or address.",
        _schema({"target": {"type": "string"}}, ["target"]),
    ),
    ToolSpec(
        "wait",
        "Wait for milliseconds (at most 10000) before the next step.",
        _schema({"ms": {"type": "integer"}}, ["ms"]),
    ),
    ToolSpec(
        "inspect",
        "Zoom into the screen region X Y W H for a closer look next turn.",
        _schema(
            {
                "x": {"type": "integer", "description": _COORD},
                "y": {"type": "integer"},
                "w": {"type": "integer"},
                "h": {"type": "integer"},
            },
            ["x", "y", "w", "h"],
        ),
    ),
    ToolSpec(
        "say",
        "Say a short reply to the user while working.",
        _schema({"text": {"type": "string"}}, ["text"]),
    ),
    ToolSpec(
        "note",
        "Remember a short note for later turns.",
        _schema({"text": {"type": "string"}}, ["text"]),
    ),
    ToolSpec(
        "done",
        "Finish the task with a short summary of what was done.",
        _schema({"summary": {"type": "string"}}, ["summary"]),
    ),
    ToolSpec(
        "ask_user",
        "Ask the user one short question when you truly cannot continue without their answer.",
        _schema({"question": {"type": "string"}}, ["question"]),
    ),
    ToolSpec(
        "act",
        "Run Heffy command lines exactly as listed in the instructions (drawing, hold/release, copy, task, or any other command).",
        _schema(
            {
                "lines": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "One command line per item.",
                }
            },
            ["lines"],
        ),
    ),
)


def acting_tools() -> list[ToolSpec]:
    return list(ACTING_TOOLS)


TOOLS_INSTRUCTION = """

Acting tools (this session acts on the screen):
- Do the task with the tools now. Click, type, press keys, open apps and finish with done; the request already says what to do, so never answer it with a question about what to do.
- Use plain text with no tool call only when the person asked a question instead of giving a task (what, why, how, explain, who, when, where, how many, translate, summarize). Then give the full answer as plain text.
- If you truly cannot go on without the person's answer, call ask_user with one short question, or write only that question ending with "?". Do not ask what to do when the request is already clear.
"""


_QUESTION_WORDS = {
    "what",
    "why",
    "how",
    "when",
    "where",
    "who",
    "whom",
    "whose",
    "which",
    "что",
    "кто",
    "как",
    "почему",
    "зачем",
    "где",
    "когда",
    "какой",
    "какая",
    "какое",
    "какие",
    "каких",
    "сколько",
    "чем",
    "чего",
    "отчего",
    "куда",
    "откуда",
}
_QUESTION_PREFIXES = (
    "what's",
    "how's",
    "what is",
    "how many",
    "how much",
    "can you tell",
    "could you tell",
    "do you know",
    "explain",
    "describe",
    "tell me",
    "summarize",
    "translate",
    "define",
    "compare",
    "объясни",
    "расскажи",
    "подскажи",
    "переведи",
    "опиши",
    "можно ли",
    "в чём",
    "в чем",
)


def looks_like_question(text: str) -> bool:
    """True when a reply is a question back to the person (ends with `?`)."""
    t = str(text or "").strip().rstrip("\"'»”’ \t\n")
    return t.endswith(("?", "？", "؟"))


def is_question_request(text: str) -> bool:
    """True when the person's request is a question that expects an answer
    (what/why/how/explain...) rather than a task to perform."""
    t = " ".join(str(text or "").strip().lower().split())
    if not t:
        return False
    if looks_like_question(t):
        return True
    if any(t.startswith(p) for p in _QUESTION_PREFIXES):
        return True
    first = re.split(r"[\s,.:;!—-]+", t)[0]
    return first in _QUESTION_WORDS
