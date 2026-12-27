"""Tests for ``tools/third_party_licenses.py``.

@relation(DEL-004, scope=file)
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import third_party_licenses as licenses  # noqa: E402
from third_party_licenses import Component  # noqa: E402


def dependency(name, *kinds):
    return {"pkg": name, "dep_kinds": [{"kind": kind} for kind in kinds]}


def test_only_what_ends_up_in_the_program_counts():
    nodes = {
        "core": [dependency("a", None), dependency("test", "dev"), dependency("build", "build")],
        "template": [dependency("serial", None)],
        "a": [dependency("b", "build", None)],
        "b": [],
        "test": [],
        "build": [],
        "serial": [],
    }
    names = {"core": "denlab-core"}
    resolved = {
        "workspace_members": ["core", "template"],
        "packages": [{"id": id, "name": names.get(id, id)} for id in nodes],
        "resolve": {"nodes": [{"id": id, "deps": deps} for id, deps in nodes.items()]},
    }
    assert licenses.shipped(resolved) == {"a", "b"}


def test_web_packages(tmp_path):
    packages = {"": {}}
    for name, file, dev in [
        ("react", "LICENSE", False),
        ("react-compiler-runtime", None, False),
        ("other", None, False),
        ("vite", "LICENSE.md", True),
    ]:
        folder = tmp_path / "node_modules" / name
        folder.mkdir(parents=True)
        if file:
            (folder / file).write_text(f"text of {name}\n")
        packages[f"node_modules/{name}"] = {"version": "1.0.0", "license": "MIT", "dev": dev}
    (tmp_path / "package-lock.json").write_text(json.dumps({"packages": packages}))
    assert {component.name: component.text for component in licenses.web(tmp_path)} == {
        "react": "text of react",
        "react-compiler-runtime": "text of react",
        "other": "",
    }


def test_all_license_files_of_a_package_count(tmp_path):
    for name in ("LICENSE-MIT", "NOTICE", "COPYING.md", "lib.rs", "Unlicense"):
        (tmp_path / name).write_text(name)
    assert licenses.texts_in(tmp_path).split() == ["COPYING.md", "LICENSE-MIT", "NOTICE", "Unlicense"]


def test_same_text_appears_once():
    text = licenses.document(
        [Component("a", "1", "MIT", "Same\ntext"), Component("b", "2", "MIT", "Same text"), Component("c", "3", "ISC", "Other")]
    )
    assert "- a 1 (MIT)\n- b 2 (MIT)\n- c 3 (ISC)" in text
    assert text.count("Same") == 1
    assert f"\na 1\nb 2\n{licenses.LINE}\n\nSame\ntext\n" in text


def test_text_of_a_page():
    page = "<html><head><title>No</title></head><body><h1>A &amp; B</h1>\n\n\n\n<p>C</p></body></html>"
    assert licenses.plain(page) == "A & B\n\nC"


@pytest.mark.parametrize("text, code", [("Some text", 0), ("", 1)])
def test_missing_text_is_an_error(monkeypatch, tmp_path, capsys, text, code):
    monkeypatch.setattr(licenses, "rust", lambda: [Component("crate", "1", "MIT", text)])
    monkeypatch.setattr(licenses, "web", lambda: [])
    monkeypatch.setattr(licenses, "standard_library", lambda: Component("std", "1", "MIT", "Text of std"))
    musl, output = tmp_path / "musl", tmp_path / "output"
    musl.write_text("Text of musl")
    assert licenses.main([str(output), "--musl", str(musl)]) == code
    assert output.exists() is (code == 0)
    if code:
        assert "crate 1" in capsys.readouterr().err
    else:
        content = output.read_text()
        assert all(part in content for part in ("Some text", "Text of std", "Text of musl"))


def test_the_same_targets_as_in_the_workflow():
    workflow = (ROOT / ".github" / "workflows" / "build.yml").read_text(encoding="utf-8")
    targets = " ".join(re.findall(r"^ +targets: (.+)$", workflow, re.MULTILINE)).split()
    assert sorted(targets) == sorted(licenses.TARGETS)
