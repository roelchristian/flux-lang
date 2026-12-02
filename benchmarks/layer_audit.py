#!/usr/bin/env python3
"""Show tracked Rust source size and changed path fan-out between two trees."""
import argparse
from collections import Counter
import subprocess


def git(*args):
    return subprocess.check_output(["git", *args])


def tree(ref):
    return git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{tree}}").strip().decode()


def layer(path):
    parts = path.split(b"/")
    if parts[0] == b"src" and path.endswith(b".rs"):
        return "src/" + (parts[1].decode() if len(parts) > 2 else "(root)")
    return parts[0].decode() if len(parts) > 1 else "(root)"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head", nargs="?", default="HEAD")
    args = parser.parse_args()
    baseline, head = tree(args.base), tree(args.head)
    rust_files, rust_bytes = Counter(), Counter()
    for entry in git("ls-tree", "-r", "-l", "-z", baseline, "--", "src").split(b"\0"):
        if entry:
            metadata, path = entry.split(b"\t", 1)
            if path.endswith(b".rs"):
                rust_files[layer(path)] += 1
                rust_bytes[layer(path)] += int(metadata.split()[-1])
    changed = Counter(
        layer(path)
        for path in git("diff", "--name-only", "--no-renames", "-z", baseline, head).split(b"\0")
        if path
    )
    print("| Layer | Base Rust files | Base Rust bytes | Changed paths |")
    print("|---|---:|---:|---:|")
    for name in sorted(rust_files.keys() | changed.keys()):
        print(f"| {name} | {rust_files[name]} | {rust_bytes[name]} | {changed[name]} |")
    print(f"| Total | {sum(rust_files.values())} | {sum(rust_bytes.values())} | {sum(changed.values())} |")


if __name__ == "__main__":
    main()
