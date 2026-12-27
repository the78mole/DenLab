"""Writes the license texts of all components that a release of DenLab contains.

Usage: ``python tools/third_party_licenses.py OUTPUT --musl FILE``

Contains the packages in Rust, the packages of the web UI, the standard library
of Rust and, for Linux, the C library musl. The packages of the web UI must be
installed (``npm ci`` in ``web``). Ends with exit code 1 if a text is missing.

@relation(DEL-004, scope=file)
"""

from __future__ import annotations

import argparse
import html
import json
import re
import subprocess
import sys
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The targets of the job "Core" in .github/workflows/build.yml, each with its
# operating system.
TARGETS = {
    "x86_64-unknown-linux-musl": "Linux",
    "aarch64-unknown-linux-musl": "Linux",
    "x86_64-pc-windows-msvc": "Windows",
    "aarch64-apple-darwin": "macOS",
    "x86_64-apple-darwin": "macOS",
}

# Packages without a text of their own, and the one from the same project whose
# text applies.
SAME_PROJECT = {"react-compiler-runtime": "react"}

FILE = re.compile(r"(licen[cs]e|copying|notice|unlicense|copyright)", re.IGNORECASE)
LINE = "=" * 78


@dataclass(frozen=True)
class Component:
    name: str
    version: str
    license: str
    text: str
    # Operating systems whose release contains the component, empty for all.
    only: tuple[str, ...] = ()


def texts_in(folder: Path) -> str:
    """The content of all license files in the folder of a package. A link could
    lead to any file on this computer, so links do not count."""
    files = sorted(
        file for file in folder.iterdir() if FILE.match(file.name) and file.is_file() and not file.is_symlink()
    )
    return "\n\n".join(file.read_text(encoding="utf-8", errors="replace").strip() for file in files)


def shipped(resolved: dict) -> set[str]:
    """IDs of the packages that end up in the program, without those for tests
    and for the build. Procedural macros only run during the build."""
    nodes = {node["id"]: node for node in resolved["resolve"]["nodes"]}
    packages = {package["id"]: package for package in resolved["packages"]}
    waiting = [id for id in resolved["workspace_members"] if packages[id]["name"] == "denlab-core"]
    found: set[str] = set()
    while waiting:
        id = waiting.pop()
        if id in found or any("proc-macro" in target["kind"] for target in packages[id]["targets"]):
            continue
        found.add(id)
        for dependency in nodes[id]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                waiting.append(dependency["pkg"])
    return found - set(resolved["workspace_members"])


def rust() -> Iterator[Component]:
    found: dict[str, dict] = {}
    systems: dict[str, set[str]] = {}
    for target, system in TARGETS.items():
        output = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
            cwd=ROOT,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
        resolved = json.loads(output)
        wanted = shipped(resolved)
        for package in resolved["packages"]:
            if package["id"] in wanted:
                found[package["id"]] = package
                systems.setdefault(package["id"], set()).add(system)
    for id, package in found.items():
        text = texts_in(Path(package["manifest_path"]).parent)
        only = () if systems[id] == set(TARGETS.values()) else tuple(sorted(systems[id]))
        yield Component(package["name"], package["version"], package["license"] or "", text, only)


def web(folder: Path = ROOT / "web") -> Iterator[Component]:
    packages = json.loads((folder / "package-lock.json").read_text(encoding="utf-8"))["packages"]
    for path, package in packages.items():
        if path and not package.get("dev"):
            name = path.rpartition("node_modules/")[2]
            text = texts_in(folder / path)
            if not text and name in SAME_PROJECT:
                text = texts_in(folder / "node_modules" / SAME_PROJECT[name])
            yield Component(name, package["version"], package.get("license", ""), text)


def standard_library() -> Component:
    def rustc(*arguments: str) -> str:
        return subprocess.run(["rustc", *arguments], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()

    page = Path(rustc("--print", "sysroot")) / "share" / "doc" / "rust" / "COPYRIGHT-library.html"
    version = rustc("--version").split()[1]
    return Component("Rust standard library", version, "MIT OR Apache-2.0", plain(page.read_text(encoding="utf-8")))


def plain(page: str) -> str:
    """The text of an HTML page."""
    body = re.sub(r"<(head|style|script)\b.*?</\1>", "", page, flags=re.DOTALL)
    lines = [line.rstrip() for line in html.unescape(re.sub(r"<[^>]+>", "", body)).splitlines()]
    return re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()


def document(components: list[Component]) -> str:
    """All components and then every text once, with the components it is for."""
    by_text: dict[str, list[Component]] = {}
    for component in components:
        # Copies often differ only in line breaks.
        by_text.setdefault(" ".join(component.text.split()), []).append(component)
    lines = [
        f"- {component.name} {component.version} ({component.license})"
        + (f", only for {' and '.join(component.only)}" if component.only else "")
        for component in components
    ]
    parts = [
        "DenLab contains the following components from other projects. The license\n"
        "of DenLab itself is in the file LICENSE.",
        "\n".join(lines),
    ]
    for same in by_text.values():
        names = "\n".join(f"{component.name} {component.version}" for component in same)
        parts.append(f"{LINE}\n{names}\n{LINE}\n\n{same[0].text}")
    return "\n\n".join(parts) + "\n"


def main(arguments: list[str]) -> int:
    parser = argparse.ArgumentParser(description="License texts for a release of DenLab")
    parser.add_argument("output", type=Path)
    parser.add_argument("--musl", type=Path, required=True, help="license text of the C library musl")
    options = parser.parse_args(arguments)
    packages = sorted({*rust(), *web()}, key=lambda component: (component.name.lower(), component.version))
    # Ubuntu's package brings the text without the version.
    musl = Component("musl", "libc", "MIT", options.musl.read_text(encoding="utf-8").strip(), ("Linux",))
    components = [*packages, standard_library(), musl]
    if missing := [component for component in components if not component.text]:
        for component in missing:
            print(f"no license text: {component.name} {component.version}", file=sys.stderr)
        return 1
    options.output.write_text(document(components), encoding="utf-8")
    print(f"{len(components)} components")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
