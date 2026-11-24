"""Render project documentation and check local file and heading links."""

from html.parser import HTMLParser
from pathlib import Path
import subprocess
from urllib.parse import unquote, urlsplit


class Document(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = set()
        self.links = []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            self.ids.add(attrs["id"])
        if tag == "a" and attrs.get("href"):
            self.links.append(attrs["href"])


def main():
    root = Path(__file__).resolve().parents[1]
    files = sorted(root.glob("*.md")) + sorted((root / "docs").rglob("*.md"))
    documents = {}
    for path in files:
        html = subprocess.check_output(
            ["pandoc", "--from=gfm", "--to=html5", str(path)],
            text=True,
            encoding="utf-8",
        )
        document = Document()
        document.feed(html)
        documents[path] = document

    missing = []
    for path, document in documents.items():
        for link in document.links:
            url = urlsplit(link)
            if url.scheme or url.netloc:
                continue
            target = (path.parent / unquote(url.path)).resolve() if url.path else path
            if not target.exists() or (
                url.fragment and target in documents
                and unquote(url.fragment) not in documents[target].ids
            ):
                missing.append(f"{path.relative_to(root)} → {link}")
    if missing:
        raise SystemExit("\n".join(missing))
    print(f"{len(files)} documents rendered, all local links resolved")


if __name__ == "__main__":
    main()
