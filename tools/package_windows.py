"""Build a local release ZIP, checksum and WinGet manifests. Never uploads files."""
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import sys
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile

from third_party_notices import ROOT, OUTPUT, generate

PACKAGE = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]
VERSION = PACKAGE["version"]
REPO = PACKAGE["repository"]
IDENTIFIER = "LighterJourneys.DiskMiser"
SCHEMA = "1.28.0"


def write_manifests(dest, asset, digest):
    folder = dest / "manifests" / "l" / "LighterJourneys" / "DiskMiser" / VERSION
    folder.mkdir(parents=True, exist_ok=True)
    manifests = {
        "version": ("", "DefaultLocale: en-US"),
        "defaultLocale": (".locale.en-US", f"""PackageLocale: en-US
Publisher: Lighter Journeys
PublisherUrl: {REPO.rsplit('/', 1)[0]}
PublisherSupportUrl: {REPO}/issues
PackageName: DiskMiser
PackageUrl: {REPO}
License: MIT
LicenseUrl: {REPO}/blob/v{VERSION}/LICENSE
ShortDescription: Explore disk usage with an interactive treemap and a read-only command-line tool.
Description: |-
  DiskMiser scans local storage and shows which files and folders use the most space.
  Review cleanup suggestions, inspect Git worktrees and create verified ZIP archives.
  The command-line tool prints directory trees, ranked lists and JSON reports.
Moniker: diskmiser
Tags:
- disk-space
- disk-usage
- storage
- treemap
ReleaseNotesUrl: {REPO}/releases/tag/v{VERSION}"""),
        "installer": (".installer", f"""InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
- RelativeFilePath: DiskMiser.exe
  PortableCommandAlias: diskmiser
- RelativeFilePath: diskmiser-cli.exe
  PortableCommandAlias: diskmiser-cli
Installers:
- Architecture: x64
  InstallerUrl: {REPO}/releases/download/v{VERSION}/{asset}
  InstallerSha256: {digest.upper()}"""),
    }
    for kind, (suffix, content) in manifests.items():
        manifest = f"""# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{SCHEMA}.schema.json

PackageIdentifier: {IDENTIFIER}
PackageVersion: {VERSION}
{content}
ManifestType: {kind}
ManifestVersion: {SCHEMA}
"""
        (folder / f"{IDENTIFIER}{suffix}.yaml").write_text(manifest, encoding="utf-8", newline="\n")
    return folder


def main():
    if sys.platform != "win32" or "host: x86_64-pc-windows-msvc" not in subprocess.check_output(
        ["rustc", "-vV"], text=True
    ):
        raise SystemExit("Build on Windows with the x86_64-pc-windows-msvc Rust toolchain.")
    dest = ROOT / "dist" / "public" / VERSION
    dest.mkdir(parents=True, exist_ok=True)
    asset = dest / f"DiskMiser-{VERSION}-windows-x64.zip"
    if asset.exists():
        raise SystemExit(f"Refusing to replace {asset}. Keep published versions immutable.")
    target = ROOT / "target" / "public"
    flags = [f"--remap-path-prefix={Path.home()}=home", f"--remap-path-prefix={ROOT}=DiskMiser"]
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=str(target))
    subprocess.run(["cargo", "build", "--release", "--locked", "--bins"], cwd=ROOT, env=env, check=True)
    generate()
    files = {
        "DiskMiser.exe": target / "release" / "diskmiser.exe",
        "diskmiser-cli.exe": target / "release" / "diskmiser-cli.exe",
        "THIRD-PARTY-NOTICES.txt": OUTPUT,
        **{name: ROOT / name for name in ("LICENSE", "README.md", "CLI.md", "COMPRESSION.md")},
    }
    contents = {name: path.read_bytes() for name, path in files.items()}
    for name, data in contents.items():
        for prefix in (Path.home(), ROOT):
            for encoding in ("utf-8", "utf-16-le"):
                if str(prefix).encode(encoding).lower() in data.lower():
                    raise SystemExit(f"Local build path found in {name}")
    with ZipFile(asset, "x", ZIP_DEFLATED, compresslevel=9) as archive:
        for name, data in contents.items():
            archive.writestr(name, data)
    with ZipFile(asset) as archive:
        if archive.namelist() != list(contents) or any(archive.read(k) != v for k, v in contents.items()):
            raise SystemExit("Archive verification failed.")
    digest = sha256(asset.read_bytes()).hexdigest()
    (dest / "SHA256SUMS.txt").write_text(f"{digest}  {asset.name}\n", encoding="ascii", newline="\n")
    folder = write_manifests(dest, asset.name, digest)
    print(asset, folder, sep="\n")
    subprocess.run(["winget", "validate", "--manifest", str(folder), "--disable-interactivity"], check=True)


if __name__ == "__main__":
    main()
