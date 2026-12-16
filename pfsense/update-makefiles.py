#!/usr/bin/env python3
"""Synchronize the pfSense port with Cargo.toml and Cargo.lock (Python 3.11+)."""

import argparse
from pathlib import Path
import re
import sys
import tomllib


PORT_DIR = Path(__file__).resolve().parent
REPO_DIR = PORT_DIR.parent
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


def load_toml(path):
    with path.open("rb") as file:
        return tomllib.load(file)


def generate_crates(lock):
    registry_crates = []
    git_crates = []

    for package in lock["package"]:
        source = package.get("source")
        name = package["name"]

        if source is None:
            # Local/workspace crates do not need to be downloaded by the port.
            continue
        if source == CRATES_IO:
            registry_crates.append(f"{name}-{package['version']}")
        elif source.startswith("git+"):
            # Retain the entire locked Git URL and commit. BSD make treats an
            # unescaped '#' as the beginning of a comment.
            if not re.search(r"#[0-9a-fA-F]{40}$", source):
                raise ValueError(f"Git dependency {name} has no locked commit: {source}")
            git_crates.append(f"{name}@{source}".replace("#", r"\#"))
        else:
            raise ValueError(f"Unsupported dependency source for {name}: {source}")

    # Match the FreeBSD cargo-crates format: registry crates first, then Git
    # crates, each sorted lexicographically for reproducible diffs.
    crates = sorted(registry_crates) + sorted(git_crates)
    header = "# Generated from Cargo.lock by pfsense/update-makefiles.py.\n"
    if not crates:
        return header + "CARGO_CRATES=\n"
    return header + "CARGO_CRATES= \\\n\t" + " \\\n\t".join(crates) + "\n"


def update_version(makefile, version):
    updated, count = re.subn(
        r"(?m)^([ \t]*PORTVERSION[ \t]*=[ \t]*)[^\s#]+",
        lambda match: match.group(1) + version,
        makefile,
    )
    if count != 1:
        raise ValueError(f"Expected exactly one PORTVERSION in Makefile; found {count}")
    return updated


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check", action="store_true", help="Fail if either Makefile is out of date without modifying it."
    )
    args = parser.parse_args()

    try:
        version = load_toml(REPO_DIR / "Cargo.toml")["package"]["version"]
        lock = load_toml(REPO_DIR / "Cargo.lock")
        makefile = PORT_DIR / "Makefile"
        crates_file = PORT_DIR / "Makefile.crates"

        # Prepare both outputs before writing either file so invalid inputs
        # cannot leave the port partially synchronized.
        expected = {
            makefile: update_version(makefile.read_text(encoding="utf-8"), version),
            crates_file: generate_crates(lock),
        }
        stale = [
            path for path, contents in expected.items()
            if not path.exists() or path.read_text(encoding="utf-8") != contents
        ]

        if not stale:
            print(f"pfSense Makefiles are up to date (version {version}).")
            return 0

        if args.check:
            for path in stale:
                print(f"Out of date: {path.relative_to(REPO_DIR)}", file=sys.stderr)
            print("Run ./pfsense/update-makefiles.py and commit the changes.", file=sys.stderr)
            return 1

        for path in stale:
            path.write_text(expected[path], encoding="utf-8")
            print(f"Updated {path.relative_to(REPO_DIR)}")
        print(f"pfSense package version: {version}")
        return 0
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Unable to synchronize pfSense Makefiles: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
