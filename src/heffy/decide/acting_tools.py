"""Acting tools and the acting-first instruction for Drive mode.

In Drive the planner sends these tools with every request. The model does the
task by calling them; plain text is kept for an answer to a question the user
asked, and a question back to the user keeps the conversation going.
"""

from __future__ import annotations

import re
from functools import lru_cache

from ..types import ToolSpec

# 026-B5 review: the tools are built for the space the model writes points
# in. Gemini models (and other norm1000 adapters) point on the 0-1000 grid,
# not in pixels: the descriptions say so and the grid bounds the numbers.
_COORD_SPACES = {
    "pixels": "Screenshot pixel coordinate (origin top-left).",
    "norm1000": "Point on the 0-1000 grid of the screenshot (x from the left, y from the top).",
}
_GRID = 1000


def _schema(properties: dict, required: list[str] | None = None) -> dict:
    return {"type": "object", "properties": properties, "required": required or []}


def _coord(schema: dict, coord_text: str, bounded: bool) -> dict:
    """One integer argument that names a place or a size on the screen."""
    out = {**schema, "description": coord_text}
    if bounded:
        out["minimum"], out["maximum"] = 0, _GRID
    return out


def _acting_tools(space: str) -> tuple[ToolSpec, ...]:
    """One tool per common command plus `act` for the rest of the grammar and
    `ask_user` for a question back to the person. Argument names and order
    match the command line grammar (heffy.commands)."""
    coord = _COORD_SPACES.get(space, _COORD_SPACES["pixels"])
    bounded = space == "norm1000"
    grid = f"grid units (0-{_GRID})" if bounded else "pixels"

    def at() -> dict:
        return _coord({"type": "integer"}, coord, bounded)

    def span() -> dict:
        return _coord({"type": "integer"}, f"Width of the region in {grid}.", bounded)

    return (
        ToolSpec("click", "Click on the screen at X Y.", _schema({"x": at(), "y": at()}, ["x", "y"])),
        ToolSpec("double", "Double-click on the screen at X Y.", _schema({"x": at(), "y": at()}, ["x", "y"])),
        ToolSpec("move", "Move the mouse pointer to X Y.", _schema({"x": at(), "y": at()}, ["x", "y"])),
        ToolSpec(
            "drag",
            "Drag from X1 Y1 to X2 Y2.",
            _schema({"x1": at(), "y1": at(), "x2": at(), "y2": at()}, ["x1", "y1", "x2", "y2"]),
        ),
        ToolSpec(
            "scroll",
            "Scroll at X Y by DX DY (an amount, not a place; DY > 0 scrolls down).",
            _schema(
                {"x": at(), "y": at(), "dx": {"type": "integer"}, "dy": {"type": "integer"}},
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
            _schema({"x": at(), "y": at(), "w": span(), "h": span()}, ["x", "y", "w", "h"]),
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


@lru_cache(maxsize=4)
def acting_tools(space: str = "pixels") -> tuple[ToolSpec, ...]:
    """The acting tools for the space the model writes points in (026-B5
    review): Gemini and the other norm1000 adapters get the 0-1000 grid, not
    pixel descriptions."""
    return _acting_tools(space if space in _COORD_SPACES else "pixels")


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
    "подсказать",
    "переведи",
    "опиши",
    "можно ли",
    "в чём",
    "в чем",
    "можешь подсказать",
    "можешь сказать",
    "можешь рассказать",
)
# A request phrased politely is still a task (026-B5 review, finding 8):
# "Can you open Notepad?" must be done, not answered in prose. The lead is
# stripped and what follows decides: an action verb means a task.
_POLITE_LEADS = (
    "could you please",
    "could you",
    "can you please",
    "can you",
    "would you please",
    "would you",
    "will you please",
    "will you",
    "please",
    "можешь ли ты",
    "можешь ли",
    "можешь ты",
    "можешь",
    "мог бы ты",
    "мог бы",
    "не мог бы ты",
    "не мог бы",
    "ты можешь",
)
_ACTION_VERBS = frozenset(
    {
        # English
        "open", "launch", "start", "run", "close", "quit", "exit", "click",
        "press", "tap", "type", "write", "enter", "paste", "copy", "cut", "scroll",
        "move", "drag", "switch", "find", "search", "play", "pause", "stop",
        "mute", "unmute", "maximize", "minimize", "restore", "save", "print",
        "send", "delete", "remove", "erase", "create", "make", "rename", "edit",
        "replace", "insert", "install", "uninstall", "download", "upload", "set",
        "change", "turn", "go", "navigate", "zoom", "select", "clear", "fill",
        "submit", "restart", "bring", "focus", "check", "sort", "filter",
        "reply", "forward", "share", "post", "publish",
        # Russian: imperative and infinitive
        "открой", "откройте", "открыть", "запусти", "запустите", "запустить",
        "нажми", "нажмите", "нажать", "напиши", "напишите", "написать",
        "напечатай", "напечатать", "набери", "набрать", "включи", "включить",
        "выключи", "выключить", "закрой", "закройте", "закрыть", "найди",
        "найти", "скопируй", "скопировать", "вставь", "вставить", "удали",
        "удалить", "убери", "убрать", "сотри", "стереть", "отправь", "отправить",
        "сохрани", "сохранить", "пролистай", "пролистать", "прокрути",
        "прокрутить", "поставь", "поставить", "переключи", "переключить",
        "сверни", "свернуть", "разверни", "развернуть", "скинь", "прислать",
        "создай", "создать", "измени", "изменить", "переименуй", "переименовать",
    }
)


def looks_like_question(text: str) -> bool:
    """True when a reply is a question back to the person (ends with `?`)."""
    t = str(text or "").strip().rstrip("\"'»”’ \t\n")
    return t.endswith(("?", "？", "؟"))


def _has_action_verb(text: str) -> bool:
    """Any action verb in the request, in any phrasing: "Can you delete that
    file?", "I want you to open Notepad", "пожалуйста, закрой окно"."""
    words = re.findall(r"[a-zа-яё]+", str(text or "").casefold())
    return any(w in _ACTION_VERBS for w in words)


def is_question_request(text: str) -> bool:
    """True when the person's request is a question that expects an answer
    (what/why/how/explain...) rather than a task to perform. A request that
    names an action verb (open, delete, send, write, close, ...) in any
    phrasing ("Can you delete that file?") is actionable, never a question
    (026-B5 review round 2, finding 8)."""
    t = " ".join(str(text or "").strip().lower().split())
    if not t:
        return False
    if _has_action_verb(t):
        return False
    if looks_like_question(t):
        return True
    if any(t.startswith(p) for p in _QUESTION_PREFIXES):
        return True
    first = re.split(r"[\s,.:;!—-]+", t)[0]
    return first in _QUESTION_WORDS
