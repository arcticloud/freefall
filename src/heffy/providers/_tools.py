"""Acting tools for the command-line brain.

The brain drives models with Heffy's command grammar. In acting modes it also
sends the same actions as native tools, so a model that prefers tool calls
(Anthropic, OpenAI, Gemini) acts on the screen instead of answering in chat.
A tool call comes back as Heffy command line(s), which then go through the
same parser and safety gate as text lines.
"""

from __future__ import annotations

import json
from typing import Any, Sequence

from ..commands import quote
from .base import ToolSpec

# Tool arguments that already hold a whole command line.
_LINE_ARGS = ("line", "command")
# Verbs whose string argument is a key name, not quoted text.
_RAW_ARGS = {"press": {"keys", "key"}, "hold": {"key"}, "release": {"key"}}


def anthropic_tools(tools: Sequence[ToolSpec]) -> list[dict]:
    """Tool definitions in the Anthropic Messages API format."""
    return [
        {
            "name": t.name,
            "description": t.description,
            "input_schema": t.parameters or {"type": "object", "properties": {}},
        }
        for t in tools
    ]


def openai_tool_defs(tools: Sequence[ToolSpec]) -> list[dict]:
    """Tool definitions in the OpenAI Chat Completions / Responses format."""
    return [
        {
            "type": "function",
            "function": {
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters or {"type": "object", "properties": {}},
            },
        }
        for t in tools
    ]


def openai_responses_tool_defs(tools: Sequence[ToolSpec]) -> list[dict]:
    """Tool definitions in the OpenAI Responses API format."""
    return [
        {
            "type": "function",
            "name": t.name,
            "description": t.description,
            "parameters": t.parameters or {"type": "object", "properties": {}},
        }
        for t in tools
    ]


def _gemini_schema(value: Any) -> Any:
    """JSON Schema as Gemini's function declarations read it (uppercase types,
    only the fields it accepts)."""
    if isinstance(value, list):
        return [_gemini_schema(v) for v in value]
    if not isinstance(value, dict):
        return value
    out: dict[str, Any] = {}
    for key in ("type", "description", "properties", "required", "items", "enum", "minimum", "maximum"):
        if key not in value:
            continue
        item = value[key]
        if key == "type" and isinstance(item, str):
            out[key] = item.upper()
        elif key == "properties" and isinstance(item, dict):
            out[key] = {name: _gemini_schema(s) for name, s in item.items()}
        else:
            out[key] = _gemini_schema(item)
    return out


def gemini_tools(tools: Sequence[ToolSpec]) -> list[dict]:
    """Tool definitions for Gemini `tools[].functionDeclarations`."""
    return [
        {
            "functionDeclarations": [
                {
                    "name": t.name,
                    "description": t.description,
                    "parameters": _gemini_schema(t.parameters or {"type": "object", "properties": {}}),
                }
                for t in tools
            ]
        }
    ]


def _arg(verb: str, key: str, value: Any) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    if isinstance(value, (int, float)):
        return str(value)
    if key in _RAW_ARGS.get(verb, set()):
        return str(value)
    return quote(str(value))


def tool_call_line(name: str, arguments: str | dict, tools: Sequence[ToolSpec] = ()) -> str:
    """One command line (or several, joined by newlines) for a function call:
    the verb, then its arguments in the order the tool declares them (numbers
    bare, text quoted). `ask_user` becomes a `say` line ending with '?', so the
    question reaches the person the same way a written question does."""
    name = str(name).strip()
    if isinstance(arguments, dict):
        args: dict[str, Any] = arguments
    else:
        try:
            parsed = json.loads(arguments) if str(arguments).strip() else {}
        except (json.JSONDecodeError, TypeError):
            parsed = {}
        args = parsed if isinstance(parsed, dict) else {}
    if name == "ask_user":
        question = args.get("question") or args.get("text") or args.get("message") or args.get("line") or ""
        if not isinstance(question, str):
            question = str(question)
        question = " ".join(question.split())
        if question and not question.endswith(("?", "？")):
            question += "?"
        return f"say {quote(question)}" if question else ""
    if name == "act":
        lines = args.get("lines")
        if isinstance(lines, list):
            return "\n".join(str(item).strip() for item in lines if isinstance(item, str) and item.strip())
        for key in _LINE_ARGS:
            if isinstance(args.get(key), str) and len(args) == 1:
                return args[key].strip()
    for key in _LINE_ARGS:
        if isinstance(args.get(key), str) and len(args) == 1:
            return args[key].strip()
    spec = next((t for t in tools if t.name == name), None)
    order = list((spec.parameters.get("properties") or {}) if spec else ())
    order += [k for k in args if k not in order]
    parts = [name] + [_arg(name, k, args[k]) for k in order if k in args and args[k] is not None]
    return " ".join(parts)
