"""Package the source required by the on-device Linux and Apple Silicon installers."""

import json
import tarfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERSION = json.loads((ROOT / "app/package.json").read_bytes())["version"]
PREFIX = f"xync-svg-{VERSION}"
OUTPUT = ROOT / "installers" / f"{PREFIX}-mac-linux-source.tar.gz"
FILES = (
    "Cargo.toml", "Cargo.lock", "LICENSE", "NOTICE", "README.md", "CHANGELOG.md",
    "Install xync-svg.command", "Install on Linux.sh",
    "app/package.json", "app/bun.lock", "app/tsconfig.json", "app/vite.config.ts",
    "app/index.html", "app/design/xync.svg", "app/src-tauri/build.rs", "app/src-tauri/Cargo.toml",
    "app/scripts/ui-smoke.ts", "scripts/build-cpu.ts", "app/src-tauri/installer-hooks.nsh",
)
DIRECTORIES = (
    "catalog", "crates", "app/src", "app/src-tauri/src",
    "app/src-tauri/icons", "app/src-tauri/capabilities",
)


def main():
    files = {ROOT / name for name in FILES}
    for folder in DIRECTORIES:
        files.update(p for p in (ROOT / folder).rglob("*") if p.is_file())
    files.update((ROOT / "app/src-tauri").glob("tauri*.json"))
    OUTPUT.parent.mkdir(exist_ok=True)
    temporary = OUTPUT.with_suffix(".part")
    with tarfile.open(temporary, "w:gz") as archive:
        for path in sorted(files):
            name = path.relative_to(ROOT).as_posix()
            entry = archive.gettarinfo(str(path), f"{PREFIX}/{name}")
            entry.mode = 0o755 if name.endswith((".command", ".sh")) else 0o644
            entry.uid = entry.gid = 0
            entry.uname = entry.gname = ""
            with path.open("rb") as source:
                archive.addfile(entry, source)
    temporary.replace(OUTPUT)
    print(OUTPUT)


if __name__ == "__main__":
    main()
