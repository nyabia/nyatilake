"""Check existing public URLs against two local origin routes without changing DNS."""
import argparse
import hashlib
import json
import subprocess
import sys
import tempfile
from email.parser import BytesParser
from pathlib import Path
from urllib.parse import urlsplit


def sample(url, port, method, ranged, args):
    parsed = urlsplit(url)
    origin = urlsplit(args.origin)
    if (parsed.scheme, parsed.netloc) != (origin.scheme, origin.netloc) or parsed.fragment:
        raise ValueError("Manifest contains a URL outside the configured origin")
    destination = f"{origin.hostname}:{origin.port or (443 if origin.scheme == 'https' else 80)}:127.0.0.1:{port}"
    with tempfile.TemporaryDirectory() as tmp:
        header_file = Path(tmp) / "headers"
        command = ["curl", "--disable", "--silent", "--globoff", "--path-as-is", "--http1.1",
                   "--noproxy", "*", "--proto", "=http,https", "--max-time", str(args.timeout),
                   "--connect-to", destination, "--dump-header", str(header_file)]
        if args.ca:
            command += ["--cacert", args.ca]
        if method == "HEAD":
            command += ["--head", "--output", "/dev/null"]
        if ranged:
            command += ["--range", "0-15"]
        command += ["--", url]
        with subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as process:
            digest = hashlib.file_digest(process.stdout, "sha256").digest()
            if process.wait() != 0:
                raise ValueError("Could not read the local origin route")
        status, headers = header_file.read_bytes().split(b"\r\n", 1)
        status = int(status.split()[1])
        headers = BytesParser().parsebytes(headers)
        representation = tuple(headers.get(key) for key in (
            "Content-Type", "Content-Encoding", "Content-Length", "Content-Range", "Content-Disposition",
            "Cache-Control", "Access-Control-Allow-Origin", "X-Content-Type-Options"))
        return status, representation, digest


def check(args):
    origin = urlsplit(args.origin)
    if (origin.scheme not in {"http", "https"} or not origin.hostname or origin.username is not None
            or origin.password is not None or origin.path not in {"", "/"} or origin.query or origin.fragment):
        raise ValueError("Supply a single HTTP(S) origin")
    if args.before_port == args.after_port or not all(1 <= p <= 65535 for p in (args.before_port, args.after_port)):
        raise ValueError("Supply distinct local TCP route ports")
    counts = {200: 0, 403: 0, 404: 0}
    for number, raw in enumerate(args.manifest, 1):
        entry = json.loads(raw)
        url, expected = entry["url"], entry.get("status")
        if expected is not None and expected not in counts:
            raise ValueError(f"Line {number} must declare expected status 200, 403 or 404")
        for method, ranged in [("HEAD", False), ("GET", False), ("GET", True)]:
            previous = sample(url, args.before_port, method, ranged, args)
            current = sample(url, args.after_port, method, ranged, args)
            if expected is None:
                expected = previous[0]
                if expected not in counts:
                    raise ValueError(f"Unexpected status on frozen route at line {number}")
            allowed = {200, 206} if expected == 200 and ranged else {expected}
            if previous[0] not in allowed or current[0] != previous[0]:
                raise ValueError(f"Status differs from expectation at line {number} ({method}, range={ranged})")
            if expected == 200 and previous != current:
                raise ValueError(f"Headers or bytes differ at line {number} ({method}, range={ranged})")
        counts[expected] += 1
    if not counts[200]:
        raise ValueError("No available objects on the frozen origin. Confirm the route and manifest.")
    print(f"Matched legacy routes: {counts[200]} available, {counts[403]} forbidden, {counts[404]} not found")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", required=True)
    parser.add_argument("--before-port", type=int, required=True)
    parser.add_argument("--after-port", type=int, required=True)
    parser.add_argument("--manifest", type=argparse.FileType("r"), required=True, help="private JSON Lines file with url and status")
    parser.add_argument("--ca", help="local rehearsal TLS CA bundle")
    parser.add_argument("--timeout", type=int, default=300)
    try:
        check(parser.parse_args())
    except (ValueError, OSError, KeyError) as error:
        sys.exit(str(error))
