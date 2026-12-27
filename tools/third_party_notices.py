"""Generate Windows binary notices offline with Python 3.11+ and Cargo."""

import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
OUTPUT = ROOT / "target" / "THIRD-PARTY-NOTICES.txt"


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--locked", "--offline", *args],
        cwd=ROOT,
        encoding="utf-8",
    )


def dependencies():
    """Use the resolved runtime graph, excluding tests, build tools and macros."""
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    locked = {(p["name"], p["version"]) for p in lock["package"]}
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    packages = {(p["name"], p["version"]): p for p in metadata["packages"]}
    tree = cargo("tree", "--target", TARGET, "--prefix", "none",
                 "--edges", "normal,no-proc-macro", "--format", "{p}")
    names = {}
    for line in tree.splitlines():
        name, version, *_ = line.split()
        if name == "diskmiser":
            continue
        key = name, version.removeprefix("v")
        if key not in locked or key not in packages:
            raise ValueError(f"Unknown package {key}")
        p = packages[key]
        names[key] = p
    return [names[key] for key in sorted(names)]


def read(path):
    return path.read_text(encoding="utf-8-sig").strip("\n")


def generate():
    deps = dependencies()
    texts = {}
    index = []
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in deps}
    for p in deps:
        name = p["name"]
        root = Path(p["manifest_path"]).parent
        files = [f for f in root.iterdir() if f.is_file() and
                 re.match(r"^(?:un)?licen[sc]e|^(?:notice|copying|copyright|authors)\b", f.name, re.I)]
        parts = {}
        if not files:
            # These packages declare their SPDX license but omit the text.
            # Use the same standard terms shipped by other locked dependencies.
            if p["license"] == "BSL-1.0":
                parts["Boost Software License 1.0"] = read(roots["error-code"] / "LICENSE")
            elif "Apache-2.0" in p["license"] and (
                p["repository"].startswith("https://github.com/emilk/egui") or name == "profiling"
            ):
                parts["Apache License 2.0"] = read(roots["ab_glyph"] / "LICENSE")
            else:
                raise ValueError(f"Missing license for {root.name}")
        if name == "regex-syntax":
            files.append(root / "src/unicode_tables/LICENSE-UNICODE")
        if name == "tracing-core":
            files.append(root / "src/spin/LICENSE")
        if name == "epaint_default_fonts":
            files.extend((root / "fonts").glob("*.txt"))
            # Copyright strings from the fonts' OpenType name tables.
            parts["NotoEmoji-Regular.ttf"] = "Copyright 2013 Google Inc. All Rights Reserved."
            parts["Ubuntu-Light.ttf"] = "Copyright 2011 Canonical Ltd.  Licensed under the Ubuntu Font Licence 1.0"
        if name == "egui-phosphor":
            # The Phosphor font has its own MIT license, separate from its wrapper.
            # The first upstream license is identified in the TTF name table.
            body = read(root / "LICENSE-MIT")
            parts["Phosphor Icons"] = (
                "https://github.com/phosphor-icons/homepage/blob/master/LICENSE\n"
                "https://github.com/phosphor-icons/web/blob/master/LICENSE\n\n"
                "MIT License\n\nCopyright (c) 2020 Phosphor Icons\n"
                "Copyright (c) 2020-2021 Phosphor Icons\n\n"
                + body[body.index("Permission is hereby granted"):]
            )
        for f in sorted(files):
            parts[f.relative_to(root).as_posix()] = read(f)
        refs = []
        for label, text in parts.items():
            if not text.strip():
                raise ValueError(f"Empty notice for {root.name}: {label}")
            number = texts.setdefault(text, len(texts) + 1)
            refs.append(f"  [{number}] {label}")
        index.append(f"{name} {p['version']}  ({p['license']})\n" + "\n".join(refs))

    output = [
        "DiskMiser | Third-party notices for Windows x64",
        "The GUI and CLI use the following Rust packages and bundled fonts.\n"
        "License expressions come from package metadata. Numbers refer to the\n"
        "notice texts below. Identical texts are printed once.",
        *index,
        "License and attribution texts",
        *(f"[{number}]\n{text}" for text, number in texts.items()),
    ]
    OUTPUT.parent.mkdir(exist_ok=True)
    OUTPUT.write_text("\n\n".join(output) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(deps)} packages, {len(texts)} unique notices in {OUTPUT.relative_to(ROOT)}")


if __name__ == "__main__":
    generate()
