"""Checks the licenses of all components that DenLab uses.

Usage: ``python tools/check_licenses.py [rust] [web] [python]``

======  ===================================================================
rust    all packages in ``Cargo.lock``
web     all packages in ``web/package-lock.json``
python  all packages that are installed next to this program
======  ===================================================================

Ends with exit code 1 if a license is missing, unknown or not allowed. To allow
one, add it below and give the reason in the pull request.

@relation(ARCH-014, scope=file)
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from collections.abc import Iterator
from dataclasses import dataclass
from importlib import metadata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Open source licenses without conditions for the code of DenLab itself, by
# their SPDX identifiers.
ALLOWED = {
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "ISC",
    "MIT",
    "PSF-2.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
}
# Additionally for tools that build or test DenLab and are not part of it.
ALLOWED_FOR_TOOLS = {"BlueOak-1.0.0", "MPL-2.0"}

# Packages whose metadata does not state the license clearly, checked by hand.
EXCEPTIONS = {
    # Public domain, some files BSD-2-Clause, see its COPYING.rst. Only a file
    # for Emacs is under the GPL, and the package does not contain it.
    "docutils": "BSD-2-Clause",
}

# DenLab itself.
OWN = {"denlab-drivers", "denlab-my-supply"}

# Python packages often have a name instead of an SPDX identifier.
NAMES = {
    "apache 2.0": "Apache-2.0",
    "apache license 2.0": "Apache-2.0",
    "apache software license": "Apache-2.0",
    "bsd": "BSD-3-Clause",
    "bsd license": "BSD-3-Clause",
    "mit license": "MIT",
    "mozilla public license 2.0 (mpl 2.0)": "MPL-2.0",
    "psfl": "PSF-2.0",
    "python software foundation license": "PSF-2.0",
    "the unlicense (unlicense)": "Unlicense",
}


@dataclass(frozen=True)
class Component:
    name: str
    version: str
    license: str | None
    #: Only builds or tests DenLab.
    tool: bool = False

    @property
    def allowed(self) -> bool:
        licenses = ALLOWED | ALLOWED_FOR_TOOLS if self.tool else ALLOWED
        return self.license is not None and fits(self.license, licenses)


def fits(expression: str, allowed: set[str]) -> bool:
    """Whether an SPDX expression can be fulfilled with the allowed licenses."""
    tokens = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))
    position = 0

    def peek() -> str:
        return tokens[position] if position < len(tokens) else ""

    def take() -> str:
        nonlocal position
        position += 1
        return tokens[position - 1] if position <= len(tokens) else ""

    def either() -> bool:
        result = both()
        while peek() == "OR":
            take()
            # Not "result or both()", which would not read the rest.
            result = both() or result
        return result

    def both() -> bool:
        result = single()
        while peek() == "AND":
            take()
            result = single() and result
        return result

    def single() -> bool:
        name = take()
        if name == "(":
            result = either()
            return take() == ")" and result
        if peek() == "WITH":
            name = f"{name} {take()} {take()}"
        return name in allowed

    # Something left over means that this is not a valid expression.
    return either() and position == len(tokens)


def rust() -> Iterator[Component]:
    """Includes the packages for other operating systems and for tests."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    output = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
    for package in json.loads(output)["packages"]:
        # The packages of the workspace have no source.
        if package["source"] is not None:
            yield Component(package["name"], package["version"], package["license"])


def web(lock: Path = ROOT / "web" / "package-lock.json") -> Iterator[Component]:
    for path, package in json.loads(lock.read_text(encoding="utf-8"))["packages"].items():
        if path:
            name = path.rpartition("node_modules/")[2]
            yield Component(name, package.get("version", ""), package.get("license"), package.get("dev", False))


def normalized(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def python_license(package: metadata.PackageMetadata) -> str | None:
    if (name := normalized(package["Name"])) in EXCEPTIONS:
        return EXCEPTIONS[name]
    if expression := package.get("License-Expression"):
        return expression
    # Some packages put the whole text here. Its first line is the name.
    if stated := (package.get("License") or "").strip():
        first = stated.splitlines()[0].strip()
        return NAMES.get(first.lower(), first)
    # Several licenses may be a choice or apply to different parts, so all of
    # them must be allowed.
    names = [
        classifier.rpartition(" :: ")[2]
        for classifier in package.get_all("Classifier") or []
        if classifier.startswith("License :: ") and classifier != "License :: OSI Approved"
    ]
    return " AND ".join(NAMES.get(name.lower(), name) for name in names) or None


def part_of_the_drivers() -> set[str]:
    """Packages that are installed with the drivers, not only for tests."""
    from packaging.requirements import Requirement

    found: set[str] = set()
    waiting = ["denlab-drivers"]
    while waiting:
        name = normalized(waiting.pop())
        if name in found:
            continue
        found.add(name)
        try:
            requirements = metadata.requires(name) or []
        except metadata.PackageNotFoundError:
            continue  # Only for another operating system.
        for requirement in map(Requirement, requirements):
            if requirement.marker is None or requirement.marker.evaluate({"extra": ""}):
                waiting.append(requirement.name)
    return found


def python() -> Iterator[Component]:
    shipped = part_of_the_drivers()
    for distribution in metadata.distributions():
        name = normalized(distribution.metadata["Name"])
        if name not in OWN:
            license = python_license(distribution.metadata)
            yield Component(name, distribution.version, license, name not in shipped)


SOURCES = {"rust": rust, "web": web, "python": python}


def main(names: list[str]) -> int:
    if unknown := set(names) - set(SOURCES):
        print(f"unknown: {', '.join(sorted(unknown))}. Possible: {', '.join(SOURCES)}", file=sys.stderr)
        return 2
    failed = False
    for name in names or SOURCES:
        components = sorted(set(SOURCES[name]()), key=lambda component: (component.name, component.version))
        refused = [component for component in components if not component.allowed]
        print(f"{name}: {len(components)} components, {len(refused)} not allowed")
        for component in refused:
            use = "only a tool" if component.tool else "part of DenLab"
            print(f"  {component.name} {component.version} ({use}): {component.license or 'no license stated'}")
        # Nothing found means that the check itself does not work.
        failed |= bool(refused) or not components
    return int(failed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
