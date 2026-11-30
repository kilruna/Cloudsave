"""Stamp the Cargo packages, lockfile and AppStream metadata for a release build."""

import re
import sys
from datetime import datetime, timezone
from pathlib import Path


def replace_once(path, pattern, replacement):
    source = path.read_text(encoding="utf-8")
    updated, count = re.subn(pattern, replacement, source)
    if count != 1:
        raise ValueError(f"Expected one match in {path}, found {count}")
    path.write_text(updated, encoding="utf-8")


def main(version):
    number = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(rf"{number}\.{number}\.{number}", version):
        raise ValueError(f"Invalid release version: {version}")

    lockfile = Path("Cargo.lock")
    for package in ("cloudsave-app", "cloudsave-cli", "cloudsave-core"):
        manifest = Path("crates") / package / "Cargo.toml"
        replace_once(manifest, r'(?m)^version = "[^"]+"$', f'version = "{version}"')
        replace_once(
            lockfile,
            rf'(?m)^(name = "{package}"\nversion = )"[^"]+"$',
            rf'\g<1>"{version}"',
        )

    metainfo = Path("data/org.cloudsave.Cloudsave.metainfo.xml")
    if f'<release version="{version}"' not in metainfo.read_text(encoding="utf-8"):
        today = datetime.now(timezone.utc).date().isoformat()
        replace_once(
            metainfo,
            r"(?m)^(  <releases>)$",
            rf'\g<1>\n    <release version="{version}" date="{today}"/>',
        )


if __name__ == "__main__":
    main(sys.argv[1])
