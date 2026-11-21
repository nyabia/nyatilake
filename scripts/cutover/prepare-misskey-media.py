"""Verify a decrypted Misskey export and prepare a key tree for restore-misskey-media."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
import re
import shutil
import stat
import sys

DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
FILE_FLAGS = os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW


@contextmanager
def directory(parent, parts, create=False):
    fd = os.dup(parent)
    try:
        for part in parts:
            if create:
                try:
                    os.mkdir(part, 0o700, dir_fd=fd)
                except FileExistsError:
                    pass
            child = os.open(part, DIRECTORY_FLAGS, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


@contextmanager
def regular_file(parent, name):
    with os.fdopen(os.open(name, FILE_FLAGS, dir_fd=parent), "rb") as file:
        if not stat.S_ISREG(os.fstat(file.fileno()).st_mode):
            raise ValueError("Export entries must be regular files.")
        yield file


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate manifest field.")
    return result


def read_entries(export):
    with regular_file(export, "manifest.json") as file:
        manifest = json.load(file, object_pairs_hook=unique_fields)
    if not isinstance(manifest, dict) or type(manifest.get("schema")) is not int or manifest["schema"] != 1:
        raise ValueError("Expected a schema 1 export manifest.")
    objects = manifest.get("objects")
    if not isinstance(objects, list):
        raise ValueError("Expected a manifest object list.")

    entries = {}
    for item in objects:
        if not isinstance(item, dict) or not isinstance(item.get("key"), str):
            raise ValueError("Invalid manifest object.")
        key = item["key"]
        parts = tuple(key.split("/"))
        if any(part in {"", ".", ".."} for part in parts) or re.search(r"[\\\x00-\x1f\x7f]", key):
            raise ValueError("Unsafe object key path.")
        key_hash = hashlib.sha256(key.encode("utf-8")).hexdigest()
        source = ("objects", key_hash[:2], key_hash)
        size, digest = item.get("size"), item.get("sha256")
        if (item.get("path") != "/".join(source) or type(size) is not int or size < 0
                or not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest)):
            raise ValueError("Invalid object path, size or SHA-256 in manifest.")
        if parts in entries:
            raise ValueError("Duplicate object key.")
        entries[parts] = source, size, digest
    for parts in entries:
        if any(parts[:i] in entries for i in range(1, len(parts))):
            raise ValueError("An object key conflicts with a directory.")
    total = sum(size for _, size, _ in entries.values())
    listing = manifest.get("listing")
    if (not isinstance(listing, dict)
            or type(listing.get("objects")) is not int or listing["objects"] != len(entries)
            or type(listing.get("bytes")) is not int or listing["bytes"] != total):
        raise ValueError("Manifest listing must match the object count and total bytes.")
    return entries, total


def file_state(info):
    return info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns


def verify_and_link(export, output, key, source, size, digest):
    with directory(export, source[:-1]) as source_dir, regular_file(source_dir, source[-1]) as file:
        before = file_state(os.fstat(file.fileno()))
        if before[3] != size or hashlib.file_digest(file, "sha256").hexdigest() != digest:
            raise ValueError("An object size or SHA-256 does not match the manifest.")
        if file_state(os.fstat(file.fileno())) != before:
            raise ValueError("An export object changed during verification.")
        with directory(output, key[:-1], create=True) as destination:
            os.link(source[-1], key[-1], src_dir_fd=source_dir, dst_dir_fd=destination, follow_symlinks=False)
            linked = os.stat(key[-1], dir_fd=destination, follow_symlinks=False)
            if file_state(linked) != before:
                raise ValueError("An export object changed during linking.")


def prepare(export, parent, name):
    if os.fstat(export).st_dev != os.fstat(parent).st_dev:
        raise ValueError("The export and output parent must be on the same filesystem.")
    entries, total = read_entries(export)
    os.mkdir(name, 0o700, dir_fd=parent)
    try:
        with directory(parent, [name]) as output:
            os.mkdir(".preparing", 0o700, dir_fd=output)
            with directory(output, [".preparing"]) as staging:
                for key, (source, size, digest) in entries.items():
                    verify_and_link(export, staging, key, source, size, digest)
            os.rename(".preparing", "keys", src_dir_fd=output, dst_dir_fd=output)
    except BaseException:
        shutil.rmtree(name, dir_fd=parent)
        raise
    print(f"Prepared {len(entries)} objects ({total} bytes).")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="The trees share file contents through hardlinks. Keep the export unchanged through restoration.",
    )
    parser.add_argument("export", help="private root containing the decrypted manifest.json and objects directory")
    parser.add_argument(
        "output",
        help="new path on the same filesystem; pass OUTPUT/keys to restore-misskey-media after success",
    )
    args = parser.parse_args()
    source_parts = os.path.abspath(args.export).split("/")[1:]
    output_parts = os.path.abspath(args.output).split("/")[1:]
    try:
        if not output_parts[-1]:
            raise ValueError("Choose a new output directory.")
        root = os.open("/", DIRECTORY_FLAGS)
        try:
            with directory(root, source_parts) as export, directory(root, output_parts[:-1]) as parent:
                prepare(export, parent, output_parts[-1])
        finally:
            os.close(root)
    except UnicodeError:
        sys.exit("Invalid manifest encoding.")
    except json.JSONDecodeError:
        sys.exit("Invalid export manifest JSON.")
    except ValueError as error:
        sys.exit(str(error))
    except OSError as error:
        sys.exit(f"Preparing the key tree failed (system error {error.errno}).")
    except KeyboardInterrupt:
        sys.exit("Preparation interrupted.")


if __name__ == "__main__":
    main()
