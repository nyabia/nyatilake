"""Adapt Codex, Claude Code, and omp hook events to the shared quality checks."""

import json
import sys
from pathlib import Path

from agent_quality import QualityError, format_paths, lint_pending


PATCH_HEADERS = ("*** Add File", "*** Update File", "*** Delete File")


class EventError(ValueError):
    """A recognized hook event is missing data needed to act on it."""


def required_string(value: object, field: str) -> str:
    if not isinstance(value, str) or not value:
        raise EventError(f"expected a non-empty string for {field}")
    return value


def patch_paths(command: str) -> list[str]:
    paths = []
    in_update = False
    for line in command.split("\n"):
        # The leading space of an update context line is significant. In
        # other hunks Codex permits indentation before the next header.
        header, _, path = (line.rstrip() if in_update else line.strip()).partition(": ")
        if not path:
            continue
        if header in PATCH_HEADERS:
            paths.append(path)
            in_update = header == "*** Update File"
        elif in_update and header == "*** Move to":
            paths.append(path)
    return paths


def failed_edit(event: dict) -> bool:
    response = event.get("tool_response")
    if event.get("success") is False:
        return True
    if isinstance(response, dict):
        return (
            response.get("success") is False
            or response.get("is_error") is True
            or response.get("isError") is True
            or response.get("exit_code", 0) not in (None, 0)
        )
    return False


def handle_event(event: dict) -> dict:
    name = event.get("hook_event_name")
    if name == "Stop":
        try:
            message = lint_pending(required_string(event.get("session_id"), "session_id"))
        except (QualityError, OSError) as error:
            if not event.get("stop_hook_active"):
                raise
            message = str(error)
        return {"systemMessage": message} if message else {}
    if name != "PostToolUse":
        return {}

    tool_name = event.get("tool_name")
    if tool_name not in ("apply_patch", "Edit", "Write", "omp"):
        return {}
    if event.get("tool_target_is_remote") is True or failed_edit(event):
        return {}

    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        raise EventError("expected an object for tool_input")
    if tool_name == "apply_patch":
        paths = patch_paths(required_string(tool_input.get("command"), "tool_input.command"))
    elif tool_name == "omp":
        paths = tool_input.get("paths")
        if not isinstance(paths, list) or any(not isinstance(path, str) or not path for path in paths):
            raise EventError("expected a list of non-empty strings for tool_input.paths")
    else:
        paths = [required_string(tool_input.get("file_path"), "tool_input.file_path")]

    if paths:
        session = required_string(event.get("session_id"), "session_id")
        cwd = Path(required_string(event.get("cwd"), "cwd"))
        format_paths(session, cwd, paths)
    return {}


def main() -> int:
    try:
        event = json.load(sys.stdin.buffer)
        if not isinstance(event, dict):
            raise EventError("expected a hook event JSON object on stdin")
        result = handle_event(event)
    except (json.JSONDecodeError, UnicodeDecodeError, EventError, QualityError, OSError) as exc:
        sys.stderr.buffer.write(f"agent-hook: {exc}\n".encode("utf-8", errors="backslashreplace"))
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
