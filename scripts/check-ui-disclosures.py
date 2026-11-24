"""Check disclosure call sites outside the component that provides their shared styling."""

import re
from pathlib import Path


ui = Path(__file__).resolve().parents[1] / "src" / "ui"
# RSX tags may start a line or appear inline inside another element or macro.
native_tag = re.compile(r"(?:^|[({},])\s*(details|summary)(?=\s*\{)", re.MULTILINE)
errors = []
for path in sorted(ui.rglob("*.rs")):
    if path == ui / "shared" / "disclosure.rs":
        continue
    source = path.read_text(encoding="utf-8")
    for match in native_tag.finditer(source):
        line = source.count("\n", 0, match.start(1)) + 1
        errors.append(f"{path.relative_to(ui.parent.parent)}:{line}: 공통 Disclosure를 사용하세요.")
if errors:
    raise SystemExit("\n".join(errors))
