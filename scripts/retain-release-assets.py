"""Prepare a shared /assets directory before admitting another Dioxus web replica."""
import argparse
import filecmp
from pathlib import Path
import shutil


def retain(staging, releases, check):
    sources = {}
    for public in releases:
        assets = public / 'assets'
        if not assets.is_dir() or not (public / 'index.html').is_file():
            raise ValueError(f'not a release public directory: {public}')
        for file in assets.rglob('*'):
            if file.is_symlink():
                raise ValueError(f'unexpected symlink: {file}')
            if not file.is_file():
                continue
            path = file.relative_to(assets)
            previous = sources.setdefault(path, file)
            if previous != file and not filecmp.cmp(previous, file, shallow=False):
                raise ValueError(f'conflicting release bytes at /assets/{path}')
    if not sources:
        raise ValueError('release has no assets')

    missing = []
    for path, source in sources.items():
        dest = staging / path
        if dest.is_file():
            if not filecmp.cmp(dest, source, shallow=False):
                raise ValueError(f'conflicting staged bytes at /assets/{path}')
        else:
            missing.append((source, dest))
    if check and missing:
        raise ValueError(f'{len(missing)} assets missing from shared directory')
    for source, dest in missing:
        dest.parent.mkdir(parents=True, exist_ok=True)
        with source.open('rb') as src, dest.open('xb') as out:
            shutil.copyfileobj(src, out)
    print(f'{len(sources)} distinct assets, {len(missing)} copied')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='verify only; do not copy')
    parser.add_argument('staging', type=Path, help='private staging directory for /assets')
    parser.add_argument('public', nargs='+', type=Path, help='public directory from each active release')
    args = parser.parse_args()
    try:
        retain(args.staging, args.public, args.check)
    except (OSError, ValueError) as exc:
        parser.exit(1, f'{exc}\n')
