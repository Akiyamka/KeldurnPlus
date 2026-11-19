#!/usr/bin/env python3
"""Inspect existing Rust and validate or explicitly provision the local SDK."""

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import posixpath
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = {
    "alsa-lib-devel": ("alsa-lib", "1.2.16.1-1.fc44"),
    "systemd-devel": ("systemd-libs", "259.10-1.fc44"),
}
LINKS = {
    "libasound.so": "libasound.so.2",
    "libatopology.so": "libatopology.so.2",
    "libsystemd.so": "libsystemd.so.0",
    "libudev.so": "libudev.so.1",
}


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def output(*args):
    return run(*args, capture_output=True).stdout.strip()


def project_dir():
    common = output("git", "-C", str(ROOT), "rev-parse", "--path-format=absolute", "--git-common-dir")
    return Path(common).parent


def project_path(path):
    resolved = path.resolve()
    if not resolved.is_relative_to(project_dir().resolve()):
        raise RuntimeError(f"Path is outside the project; explicit user approval is required: {path}")
    return resolved


def installed_toolchain():
    version = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    rustup_home = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    binaries = rustup_home / "toolchains" / f"{version}-x86_64-unknown-linux-gnu" / "bin"
    for name in ("cargo", "rustc", "rustdoc", "rustfmt", "cargo-fmt", "clippy-driver", "cargo-clippy"):
        if not os.access(binaries / name, os.X_OK):
            raise RuntimeError(f"Pinned Rust {version} component {name} is unavailable. "
                               "Ask for explicit user approval before installing or updating a toolchain.")
    return binaries


def prepare_build_dirs():
    project = project_dir()
    directories = [project / "target", project / ".build/cargo-home", project / ".build/tmp",
                   project / ".build/cache/sccache", project / ".build/cache/ccache",
                   project / ".build/cache/python"]
    directories += [project / ".build/xdg" / name for name in ("cache", "config", "data", "state")]
    for directory in directories:
        project_path(directory)
    for directory in directories:
        directory.mkdir(parents=True, exist_ok=True)
    return project


def package_specs():
    return [f"{name}-{version}.x86_64" for name, (_, version) in PACKAGES.items()]


def check_sdk(sdk, verify_marker=True):
    project_path(sdk)
    for _, (runtime, version) in PACKAGES.items():
        actual = output("rpm", "-q", "--qf", "%{VERSION}-%{RELEASE}.%{ARCH}", runtime + ".x86_64")
        if actual != version + ".x86_64":
            raise RuntimeError(f"Runtime {runtime}: expected {version}.x86_64, found {actual}")
    if verify_marker and json.loads((sdk / "ready.json").read_text()).get("packages") != package_specs():
        raise RuntimeError(f"SDK package marker does not match pinned development packages: {sdk}")
    for header in ("alsa/asoundlib.h", "libudev.h"):
        if not (sdk / "usr/include" / header).is_file():
            raise RuntimeError(f"Missing SDK header: {header}")
    for link, target in LINKS.items():
        actual = sdk / "usr/lib64" / link
        runtime = Path("/usr/lib64") / target
        if not actual.is_symlink() or actual.resolve(strict=True) != runtime.resolve(strict=True):
            raise RuntimeError(f"Invalid SDK linker symlink: {actual}")
    env = dict(os.environ, PKG_CONFIG_SYSROOT_DIR=str(sdk),
               PKG_CONFIG_LIBDIR=os.pathsep.join(str(sdk / p) for p in
                   ("usr/lib64/pkgconfig", "usr/share/pkgconfig")), PKG_CONFIG_PATH="",
               PKG_CONFIG_ALLOW_SYSTEM_LIBS="1", PKG_CONFIG_ALLOW_SYSTEM_CFLAGS="1")
    for library in ("alsa", "libudev"):
        flags = run("pkg-config", "--cflags", "--libs", library, env=env,
                    capture_output=True).stdout.strip()
        words = shlex.split(flags)
        if "-I" + str(sdk / "usr/include") not in words or "-L" + str(sdk / "usr/lib64") not in words:
            raise RuntimeError(f"Unrelocated {library} pkg-config flags: {flags}")
        print(f"{library}: {flags}")


def extract_rpm(rpm, stage):
    listing = run("rpm", "-qp", "--qf", "[%{FILENAMES}\t%{FILELINKTOS}\n]", str(rpm),
                  capture_output=True).stdout
    for entry in listing.splitlines():
        name, target = entry.split("\t", 1)
        if not name.startswith("/usr/") or ".." in PurePosixPath(name).parts:
            raise RuntimeError(f"Unexpected RPM path: {name}")
        if target and (target.startswith("/") or not posixpath.normpath(
            posixpath.join(posixpath.dirname(name), target)
        ).startswith("/usr/")):
            raise RuntimeError(f"Escaping RPM symlink: {name} -> {target}")
        path = stage / name.lstrip("/")
        for parent in path.parents:
            if parent == stage:
                break
            if parent.is_symlink():
                raise RuntimeError(f"RPM path has symlink parent: {name}")
    # cpio stops at its trailer; a pipe can SIGPIPE rpm2cpio on trailing padding.
    # Finish and verify conversion first, then extract from a seekable local file.
    with tempfile.TemporaryFile(dir=stage) as payload:
        run("rpm2cpio", str(rpm), stdout=payload)
        payload.seek(0)
        run("cpio", "--extract", "--make-directories", "--no-absolute-filenames",
            "--no-preserve-owner", "--quiet", cwd=stage, stdin=payload)


def install_sdk(sdk):
    project_path(sdk)
    if sdk.exists():
        if not (sdk / "ready.json").is_file():
            raise RuntimeError(f"Refusing to overwrite existing incomplete SDK: {sdk}")
        check_sdk(sdk)
        return
    for _, (runtime, version) in PACKAGES.items():
        actual = output("rpm", "-q", "--qf", "%{VERSION}-%{RELEASE}.%{ARCH}", runtime + ".x86_64")
        if actual != version + ".x86_64":
            raise RuntimeError(f"Runtime {runtime}: expected {version}.x86_64, found {actual}")
    sdk.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".keldurn-sdk-", dir=sdk.parent) as tmp:
        stage = Path(tmp)
        downloads = stage / "rpms"
        downloads.mkdir()
        specs = package_specs()
        run("dnf", "--repo=fedora", "--repo=updates",
            f"--setopt=cachedir={stage / 'dnf-cache'}", f"--setopt=logdir={stage / 'dnf-logs'}",
            f"--setopt=persistdir={stage / 'dnf-state'}",
            "download", f"--destdir={downloads}", *specs)
        for name, (_, version) in PACKAGES.items():
            rpm = downloads / f"{name}-{version}.x86_64.rpm"
            verified = output("rpmkeys", "--checksig", "--verbose", str(rpm))
            if not re.search(r"signature.*: OK", verified, re.IGNORECASE) or not re.search(
                r"digest.*: OK", verified, re.IGNORECASE
            ) or re.search(
                r"NOKEY|NOTTRUSTED|NOT OK|UNSIGNED", verified, re.IGNORECASE
            ):
                raise RuntimeError(f"RPM signature verification failed: {rpm}\n{verified}")
            identity = output("rpm", "-qp", "--qf", "%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}", str(rpm))
            if identity != f"{name}-{version}.x86_64":
                raise RuntimeError(f"Unexpected package identity: {identity}")
            extract_rpm(rpm, stage)
        for link, target in LINKS.items():
            runtime = Path("/usr/lib64") / target
            if not runtime.is_file():
                raise RuntimeError(f"Host runtime unavailable: {runtime}")
            path = stage / "usr/lib64" / link
            if not path.is_symlink():
                raise RuntimeError(f"Expected packaged linker symlink: {path}")
            path.unlink()
            path.symlink_to(runtime)
        check_sdk(stage, verify_marker=False)
        for directory in (downloads, stage / "dnf-cache", stage / "dnf-logs", stage / "dnf-state"):
            if directory.exists():
                shutil.rmtree(directory)
        (stage / "ready.json").write_text(json.dumps({"packages": specs}, indent=2) + "\n")
        stage.rename(sdk)
    check_sdk(sdk)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, help="SDK directory shared by project worktrees")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--install", action="store_true", help="provision the project SDK only; never install Rust")
    mode.add_argument("--toolchain-bin", action="store_true", help="print the existing pinned toolchain path")
    mode.add_argument("--prepare-build-dirs", action="store_true", help="create project-local build/cache directories")
    args = parser.parse_args()
    binaries = installed_toolchain()
    if args.toolchain_bin:
        print(binaries)
        return
    if args.prepare_build_dirs:
        print(prepare_build_dirs())
        return
    sdk = project_path(args.sdk or project_dir() / ".keldurn-sdk")
    if not args.install:
        check_sdk(sdk)
        return
    project = prepare_build_dirs()
    os.environ.update({
        "CARGO_HOME": str(project / ".build/cargo-home"),
        "TMPDIR": str(project / ".build/tmp"), "TMP": str(project / ".build/tmp"),
        "TEMP": str(project / ".build/tmp"),
        **{f"XDG_{name.upper()}_HOME": str(project / ".build/xdg" / name)
           for name in ("cache", "config", "data", "state")},
    })
    install_sdk(sdk)


if __name__ == "__main__":
    main()
