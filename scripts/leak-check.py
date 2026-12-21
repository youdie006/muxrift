"""Scan text for generic and locally configured denied patterns."""

import os
from pathlib import Path
import sys


def excluded(path, root):
    parts = path.relative_to(root).parts
    return any(part in {"target", ".git", ".plan-ws"} for part in parts) or any(
        pair == ("npm", "node_modules") for pair in zip(parts, parts[1:])
    )


def files(root):
    if root.is_symlink():
        return
    if root.is_file():
        yield root
        return
    if not root.is_dir():
        raise FileNotFoundError(f"scan directory does not exist: {root}")

    def fail(error):
        raise error

    for base, directories, names in os.walk(root, onerror=fail, followlinks=False):
        directory = Path(base)
        directories[:] = sorted(
            name for name in directories if not excluded(directory / name, root)
        )
        for name in sorted(names):
            path = directory / name
            if not path.is_symlink() and path.is_file():
                yield path


def scan(path, patterns):
    raw = path.read_bytes()
    if b"\0" in raw:
        return []
    text = raw.decode("utf-8", errors="surrogateescape").lower()
    hits = set()
    for pattern in patterns:
        start = text.find(pattern)
        while start != -1:
            hits.add(text.count("\n", 0, start) + 1)
            start = text.find(pattern, start + 1)
    return sorted(hits)


def main():
    pattern_files = [Path(__file__).with_name("leak-patterns.txt")]
    local = Path(__file__).with_name("leak-patterns.local")
    if local.exists():
        pattern_files.append(local)
    if extra := os.environ.get("MUXRIFT_LEAK_PATTERNS_FILE"):
        pattern_files.append(Path(extra))
    patterns = {
        line.strip().lower()
        for path in pattern_files
        for line in path.read_text().splitlines()
        if line.strip()
    }
    # Pattern configuration contains the denied text by design.
    configuration = {path.resolve() for path in pattern_files}
    found = False
    seen = set()
    for root in sys.argv[1:] or ["."]:
        for path in files(Path(root).absolute()):
            if path in seen or path.resolve() in configuration:
                continue
            seen.add(path)
            for line in scan(path, patterns):
                print(f"{path}:{line}")
                found = True
    return int(found)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        print(f"leak-check: {error}", file=sys.stderr)
        sys.exit(2)
