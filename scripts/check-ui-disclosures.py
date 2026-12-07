"""Check disclosure call sites outside the component that provides their shared styling."""

import re
import sys
from pathlib import Path


ui = Path(__file__).resolve().parents[1] / "src" / "ui"
# RSX tags may start a line or appear inline inside another element or macro.
native_tag = re.compile(r"(?:^|[({},])\s*(details|summary)(?=\s*\{)", re.MULTILINE)
errors = []
paths = (Path(arg).resolve() for arg in sys.argv[1:]) if sys.argv[1:] else ui.rglob("*.rs")
for path in sorted(paths):
    if not path.is_relative_to(ui) or path == ui / "shared" / "disclosure.rs":
        continue
    source = path.read_text(encoding="utf-8")
    for match in native_tag.finditer(source):
        line = source.count("\n", 0, match.start(1)) + 1
        errors.append(f"{path.relative_to(ui.parent.parent)}:{line}: 공통 Disclosure를 사용하세요.")
if errors:
    raise SystemExit("\n".join(errors))
