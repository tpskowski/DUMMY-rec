"""Regenerate the distribution notices from locked Windows Cargo packages."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import textwrap

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
# These packages omit the workspace-level MIT text from their .crate archives.
# The revision comes from the published package's .cargo_vcs_info.json.
UPSTREAM = {
    "emilk/egui": "21a8dcf42b84f2e8cbdcfd8b2b414488535d0d67",
    "AccessKit/accesskit": "f3026222559c7f5f46d8f25cb7404de68eb149f0",
    "aclysma/profiling": "8271551172eb6fa4cba47369aedd93790c623df9",
}


def read(path):
    return path.read_text(encoding="utf-8-sig").strip()


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--locked"], encoding="utf-8")


def packages():
    selected = set()
    metadata = {}
    for target in ("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"):
        tree = cargo("tree", "--target", target, "--prefix", "none",
                     "--edges", "normal,build", "--format", "{p}")
        selected.update(line.split(" (")[0] for line in tree.splitlines())
        data = json.loads(cargo("metadata", "--format-version", "1",
                                "--filter-platform", target))
        for p in data["packages"]:
            metadata[p["name"] + " v" + p["version"]] = p
    for key in sorted(selected, key=str.lower):
        p = metadata[key]
        if p["name"] != "dummy-rec":
            yield key, p


def documents(p):
    name = p["name"]
    folder = Path(p["manifest_path"]).parent
    repo = (p["repository"] or "").removeprefix("https://github.com/").split("/tree/")[0]
    if repo in UPSTREAM:
        rev = json.loads(read(folder / ".cargo_vcs_info.json"))["git"]["sha1"]
        if rev != UPSTREAM[repo]:
            raise SystemExit(f"Review upstream LICENSE-MIT for {repo} at {rev}")
        yield f"https://github.com/{repo}/blob/{rev}/LICENSE-MIT", read(
            ASSETS / "licenses" / (repo.split("/")[-1] + "-MIT.txt")
        )

    for file in sorted(folder.rglob("*"), key=lambda f: f.as_posix().lower()):
        path = file.relative_to(folder).as_posix()
        if not file.is_file() or path.startswith("docs/"):
            continue
        if not re.match(r"^(license|licence|notice|authors|copying|copyright|attribution|unlicense)", file.name, re.I):
            continue
        if file.name == "LICENSE-GPLv2" and name == "self_cell":
            continue  # Use the Apache-2.0 option.
        yield path, read(file)

    if name == "epaint_default_fonts":
        fonts = folder / "fonts"
        yield "Hack Regular", read(fonts / "Hack-Regular.txt")
        yield "Emoji Icon Font and egui-icons subset", read(fonts / "emoji-icon-font-mit-license.txt")
        yield "Noto Emoji", "Copyright 2013 Google Inc. All Rights Reserved.\n\n" + read(fonts / "OFL.txt")
        yield "Ubuntu Light", "Copyright 2011 Canonical Ltd.\n\n" + read(fonts / "UFL.txt")
    if name in {"gl_generator", "khronos_api"}:
        src = folder / ("lib.rs" if name == "gl_generator" else "src/lib.rs")
        yield "gl-rs", read(src).split("\n\n")[0].replace("// ", "").replace("//\n", "\n")
    if name == "khronos_api":
        egl = read(folder / "api_egl/api/egl.xml").split("<!--", 1)[1].split("-->", 1)[0]
        yield "EGL API Registry", textwrap.dedent(egl).strip()
        yield "OpenGL and WGL registries", "Copyright (c) 2013-2018 The Khronos Group Inc.\nLicensed under the Apache License, Version 2.0."


def generate():
    sections = {}
    index = []
    for key, p in packages():
        docs = list(documents(p))
        if not p["license"] or not docs:
            raise SystemExit(f"Missing license for {key}. Review this package manually.")
        index.append(f"{key} [{p['license']}]")
        for label, text in docs:
            if not text:
                raise SystemExit(f"Empty notice for {key}")
            sections.setdefault(text, []).append(f"{key} — {label}")

    for file in [ASSETS / "EVA-UI-MIT.txt", *sorted((ASSETS / "fonts").glob("*-OFL.txt"))]:
        sections.setdefault(read(file), []).append(file.name)
    intro = """DUMMY:rec — Third-party notices

The following components retain their respective copyrights and licenses.
The inventory includes both Windows x64 build targets and build dependencies.
License expressions describe the choices offered by each upstream project.
DUMMY:rec uses the Apache-2.0 option for self_cell. Identical texts are
printed once with the names of the components to which they apply.

The Rust standard library is distributed under MIT or Apache-2.0, except
where otherwise indicated. Copyrights remain with the Rust contributors.
The Rust toolchain's COPYRIGHT-library.html accompanies the GitHub release.
"""
    inventory = "\n".join(index) + "\n"
    parts = [intro, "Rust packages\n\n" + inventory]
    for text, labels in sections.items():
        parts.append("\n".join(labels) + "\n\n" + text)
    return {
        ASSETS / "rust-dependencies.txt": inventory,
        ROOT / "THIRD-PARTY-NOTICES.txt": "\n\n========\n\n".join(parts) + "\n",
    }


if __name__ == "__main__":
    os.chdir(ROOT)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, text in generate().items():
        if args.check:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                raise SystemExit(f"Stale {path.name}. Run python tools/notices.py")
        else:
            path.write_text(text, encoding="utf-8", newline="\n")
        print(f"{path.name} verified")
