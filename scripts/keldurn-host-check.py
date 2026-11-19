#!/usr/bin/env python3
"""Inspect Linux build prerequisites; never install or download anything."""

import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ("gcc", "pkgconf-pkg-config", "alsa-lib-devel", "systemd-devel")


def run(*args):
    result = subprocess.run(args, capture_output=True, text=True, check=False)
    return result.returncode, (result.stdout + result.stderr).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--commands", action="store_true", help="print installation commands only"
    )
    args = parser.parse_args()
    pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]
    version = pin["channel"]
    rustup = shutil.which("rustup") or str(
        Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "bin/rustup"
    )
    missing = []
    if shutil.which("rpm"):
        missing = [p for p in PACKAGES if run("rpm", "-q", p)[0]]
    else:
        print("Fedora RPM inventory unavailable; package commands are not applicable.")
    if args.commands:
        print("# Commands below are printed, not executed.")
        print("python3 scripts/keldurn-setup.py --install")
        print("bash scripts/keldurn-build-env.sh python3 scripts/keldurn-host-check.py")
        return 0

    problems = []
    print(f"Project: {ROOT}")
    print(f"Host: {platform.system()} {platform.machine()}")
    print(f"Pinned Rust: {version}; components: {', '.join(pin.get('components', []))}")
    if Path(rustup).is_file():
        code, output = run(rustup, "toolchain", "list")
        print(f"Installed toolchains:\n{output}")
        if code or not any(
            line.startswith(version + "-") for line in output.splitlines()
        ):
            problems.append(f"Rust {version} is not installed")
    else:
        problems.append("rustup is not installed")
    for tool in ("cc", "pkg-config"):
        print(f"{tool}: {shutil.which(tool) or 'missing'}")
        if not shutil.which(tool):
            problems.append(f"{tool} is missing")
    if shutil.which("pkg-config"):
        for library in ("alsa", "libudev"):
            code, output = run("pkg-config", "--modversion", library)
            print(f"{library}: {output.splitlines()[0] if output else 'missing'}")
            if code:
                problems.append(f"pkg-config cannot resolve {library}")
    print(f"Development packages absent from host (local SDK can replace them): {', '.join(missing) or 'none'}")
    disk = shutil.disk_usage(ROOT)
    print(f"Free project disk: {disk.free / 1024**3:.1f} GiB")
    if problems:
        print("Not ready: " + "; ".join(problems))
        print("Use --commands to inspect proposed installation commands.")
        return 1
    print("Build prerequisites found; this does not verify a build or GPU runtime.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
