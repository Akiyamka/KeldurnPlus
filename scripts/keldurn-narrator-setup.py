#!/usr/bin/env python3
"""Install KeldurnNarrator and the CatQuest voice packs into a Linux client state directory.

    python3 -I scripts/keldurn-narrator-setup.py [--state DIR] [--packs voices,books] [--offline]

- Downloads the pinned CatQuest pack archives (checked by size and SHA-256) into
  <repo>/.build/downloads/catquest, or reuses them when already there.
- Unpacks each pack into <state>/AddOns/<Pack> unchanged, except two .toc lines: `## Interface`
  becomes 11200 and `## Dependencies: CatQuest` becomes KeldurnNarrator (the client does not load
  an addon written for interface 16001 or one that needs the CatQuest core).
- Copies the addon from crates/keldurn-linux/addons/KeldurnNarrator to <state>/AddOns/KeldurnNarrator,
  keeping the player's own Data/AreaRuExtra.lua if there is one.

Run it again after a pack or the addon changes; it replaces what it installed and nothing else.
The client sees new sound files only after a full restart (not /reload).
"""
import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

PACKS = {
    "voices": {
        "dir": "CatQuest_Voices",
        "url": "https://mediafilez.forgecdn.net/files/9755/1/CatQuest_Voices-2.1.0.zip",
        "size": 1505427818,
        "sha256": "1215e9fd8955112cd6700be1f18783389bf9fe58ae86a18e673300e7c81c80c6",
    },
    "books": {
        "dir": "CatQuest_Books",
        "url": "https://mediafilez.forgecdn.net/files/9753/871/CatQuest_Books-2.0.2.zip",
        "size": 451409268,
        "sha256": "226ae76bb864ee42782965aab5257cbc7fd0c77ba8f69a926a3663fa0b86b9fb",
    },
}
ADDON = "KeldurnNarrator"
KEEP_IN_STATE = ["Data/AreaRuExtra.lua"]  # the player's own additions survive a reinstall
CLIENT_INTERFACE = "11200"
SCRIPT_MEMORY_KB = 131072  # 128 MB

repo = Path(__file__).resolve().parent.parent
common = Path(
    subprocess.run(
        ["git", "-C", str(repo), "rev-parse", "--path-format=absolute", "--git-common-dir"],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
).parent


def say(msg):
    print(f"keldurn-narrator-setup: {msg}", flush=True)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def fetch(pack, downloads, offline):
    dest = downloads / pack["url"].rsplit("/", 1)[1]
    if dest.exists() and dest.stat().st_size == pack["size"]:
        if sha256(dest) == pack["sha256"]:
            return dest
        sys.exit(f"keldurn-narrator-setup: {dest} has the right size but a wrong SHA-256; delete it")
    if offline:
        sys.exit(f"keldurn-narrator-setup: {dest} is missing and --offline was given")
    downloads.mkdir(parents=True, exist_ok=True)
    part = dest.with_suffix(dest.suffix + ".part")
    say(f"downloading {pack['url']} ({pack['size'] / 1e6:.0f} MB)")
    req = urllib.request.Request(pack["url"], headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req) as r, open(part, "wb") as out:
        shutil.copyfileobj(r, out, 1 << 20)
    if part.stat().st_size != pack["size"] or sha256(part) != pack["sha256"]:
        part.unlink()
        sys.exit(f"keldurn-narrator-setup: {dest.name} did not match its pinned size/SHA-256")
    part.rename(dest)
    return dest


def safe_members(zf, top):
    """The archive's members under top/, refusing absolute paths and `..`."""
    for info in zf.infolist():
        p = PurePosixPath(info.filename)
        if p.is_absolute() or ".." in p.parts:
            sys.exit(f"keldurn-narrator-setup: unsafe path in archive: {info.filename}")
        if not p.parts or p.parts[0] != top:
            sys.exit(f"keldurn-narrator-setup: {info.filename} is outside {top}/")
        yield info, p


def patch_toc(toc):
    text = toc.read_text(encoding="utf-8")
    text = re.sub(r"(?m)^## Interface:.*$", f"## Interface: {CLIENT_INTERFACE}", text)
    text = re.sub(r"(?m)^## Dependencies:\s*CatQuest\s*$", f"## Dependencies: {ADDON}", text)
    # The packs' News.lua is CatQuest's "what's new" for its own window, written in Lua 5.1 (`#`),
    # which the 1.12 grammar refuses; nothing here reads it.
    text = re.sub(r"(?m)^News\.lua[ \t]*\r?\n?", "", text)
    toc.write_text(text, encoding="utf-8")


def ensure_script_memory(state):
    """Raise the UI's Lua memory cap (CVar scriptMemory, KB; 1.12's default is 48 MB) to at least
    SCRIPT_MEMORY_KB in <state>/config.toml: the pack indexes alone take about 24 MB."""
    config = state / "config.toml"
    text = config.read_text(encoding="utf-8") if config.exists() else "[cvars]\n"
    m = re.search(r'(?m)^scriptMemory\s*=\s*"(-?\d+)"\s*$', text)
    if m and int(m.group(1)) >= SCRIPT_MEMORY_KB:
        return
    line = f'scriptMemory = "{SCRIPT_MEMORY_KB}"'
    if m:
        text = text[: m.start()] + line + text[m.end():]
    elif re.search(r"(?m)^\[cvars\]\s*$", text):
        text = re.sub(r"(?m)^\[cvars\]\s*$", "[cvars]\n" + line, text, count=1)
    else:
        text = text.rstrip("\n") + "\n[cvars]\n" + line + "\n"
    config.write_text(text, encoding="utf-8")
    say(f"set scriptMemory to {SCRIPT_MEMORY_KB} KB in {config}")


def install_pack(name, archive, addons):
    top = PACKS[name]["dir"]
    staging = addons / f".{top}.installing"
    if staging.exists():
        shutil.rmtree(staging)
    staging.mkdir(parents=True)
    say(f"unpacking {archive.name}")
    with zipfile.ZipFile(archive) as zf:
        for info, p in safe_members(zf, top):
            target = staging.joinpath(*p.parts[1:])
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with zf.open(info) as src, open(target, "wb") as out:
                shutil.copyfileobj(src, out, 1 << 20)
    patch_toc(staging / f"{top}.toc")
    final = addons / top
    if final.exists():
        shutil.rmtree(final)
    staging.rename(final)
    say(f"installed {top}")


def install_addon(addons):
    src = repo / "crates" / "keldurn-linux" / "addons" / ADDON
    final = addons / ADDON
    kept = {}
    for rel in KEEP_IN_STATE:
        p = final / rel
        if p.exists():
            kept[rel] = p.read_bytes()
    if final.exists():
        shutil.rmtree(final)
    shutil.copytree(src, final)
    for rel, data in kept.items():
        (final / rel).parent.mkdir(parents=True, exist_ok=True)
        (final / rel).write_bytes(data)
    say(f"installed {ADDON} from {src}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--state", type=Path, default=common / ".build" / "state" / "manual-play",
                    help="client state directory (holds AddOns/); default: the manual-play state")
    ap.add_argument("--packs", default="voices,books", help="comma-separated: voices, books, or none")
    ap.add_argument("--downloads", type=Path, default=common / ".build" / "downloads" / "catquest")
    ap.add_argument("--offline", action="store_true", help="never download; use the archives already there")
    args = ap.parse_args()

    addons = args.state / "AddOns"
    if not addons.is_dir():
        sys.exit(f"keldurn-narrator-setup: {addons} does not exist")
    packs = [p for p in args.packs.split(",") if p and p != "none"]
    for p in packs:
        if p not in PACKS:
            sys.exit(f"keldurn-narrator-setup: unknown pack {p!r} (voices, books)")
    for p in packs:
        install_pack(p, fetch(PACKS[p], args.downloads, args.offline), addons)
    install_addon(addons)
    ensure_script_memory(args.state)
    say("done; restart the client fully (not /reload) so it sees new sound files")


if __name__ == "__main__":
    main()
