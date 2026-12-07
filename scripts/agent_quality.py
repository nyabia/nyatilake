"""Format edited Rust files and lint them once at the end of the agent's turn."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]


class QualityError(Exception):
    pass


def run(args, *, cwd=ROOT, source=b""):
    result = subprocess.run(args, cwd=cwd, input=source, capture_output=True)
    if result.returncode:
        detail = (result.stdout + result.stderr).decode("utf-8", errors="replace").strip()
        raise QualityError(f"{args[0]}: {detail[-4000:]}")
    return result.stdout


def rust_sources(cwd, names):
    candidates = set()
    for name in names:
        if not name.endswith(".rs"):
            continue
        path = Path(os.path.abspath(cwd / name))
        if path.is_relative_to(ROOT) and path.is_file() and path == path.resolve():
            candidates.add(path.relative_to(ROOT).as_posix())
    if not candidates:
        return []
    listed = run(["git", "--literal-pathspecs", "ls-files", "-z", "--cached", "--others",
                  "--exclude-standard", "--", *sorted(candidates)])
    return sorted(candidates.intersection(os.fsdecode(item) for item in listed.split(b"\0")))


def pending_file(session):
    key = hashlib.sha256(session.encode("utf-8")).hexdigest()
    return ROOT / ".tmpdl" / "agent-quality" / f"{key}.jsonl"


def format_paths(session: str, cwd: Path, paths: list[str]) -> None:
    sources = rust_sources(cwd, paths)
    if not sources:
        return
    pending = pending_file(session)
    pending.parent.mkdir(parents=True, exist_ok=True)
    with pending.open("ab", buffering=0) as journal:
        journal.write((json.dumps(sources) + "\n").encode("ascii"))

    for name in sources:
        path = ROOT / name
        before = path.read_bytes()
        try:
            # stdin formats one file without traversing its `mod` declarations.
            after = run(["rustfmt", "--edition", "2021", "--emit", "stdout"],
                        cwd=path.parent, source=before)
        except QualityError as error:
            raise QualityError(f"{name}: {error}") from error
        if after != before:
            if path.read_bytes() != before:
                raise QualityError(f"{name}: file changed during rustfmt; not overwriting it")
            path.write_bytes(after)


def lint_pending(session: str) -> str:
    pending = pending_file(session)
    if not pending.is_file():
        return ""
    names = {name for line in pending.read_bytes().splitlines() for name in json.loads(line)}
    pending.unlink()
    sources = rust_sources(ROOT, names)
    if not sources:
        return ""
    output = run(["cargo", "run", "--locked", "-q", "-p", "nyatilake-lints", "--", *sources])
    ui = [name for name in sources if name.startswith("src/ui/")]
    if ui:
        run([sys.executable, "scripts/check-ui-disclosures.py", *ui])
    return "\n".join(line for line in output.decode("utf-8", errors="replace").splitlines()
                     if not line.startswith("nyatilake-lints:"))[:4000]
