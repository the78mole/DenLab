"""Tests for ``tools/check_licenses.py``.

@relation(ARCH-014, scope=file)
"""

from __future__ import annotations

import json
import sys
from email.message import Message
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import check_licenses  # noqa: E402
from check_licenses import Component, fits, python_license  # noqa: E402


@pytest.mark.parametrize(
    "expression, expected",
    [
        ("MIT", True),
        ("GPL-3.0-only", False),
        ("GPL-3.0-only OR MIT", True),
        ("MIT OR GPL-3.0-only", True),
        ("GPL-3.0-only AND MIT", False),
        ("MIT/Apache-2.0", True),
        ("(MIT OR GPL-3.0-only) AND ISC", True),
        ("MIT OR ISC AND GPL-3.0-only", True),
        ("(MIT OR ISC) AND GPL-3.0-only", False),
        ("Apache-2.0 WITH LLVM-exception", True),
        ("MIT WITH Something", False),
        ("", False),
        ("MIT ISC", False),
        ("(MIT", False),
        ("MIT OR", False),
    ],
)
def test_expressions(expression, expected):
    assert fits(expression, check_licenses.ALLOWED) is expected


def test_some_licenses_are_only_allowed_for_tools():
    assert Component("a", "1", "MPL-2.0", tool=True).allowed
    assert not Component("a", "1", "MPL-2.0").allowed
    assert not Component("a", "1", None, tool=True).allowed


@pytest.mark.parametrize(
    "fields, expected",
    [
        ({"License-Expression": "MIT", "License": "other"}, "MIT"),
        ({"License": "BSD"}, "BSD-3-Clause"),
        ({"License": "MIT License\n\nCopyright (c) someone"}, "MIT"),
        ({"Classifier": "License :: OSI Approved :: MIT License"}, "MIT"),
        ({"Classifier": "License :: OSI Approved"}, None),
        ({}, None),
    ],
)
def test_license_of_a_python_package(fields, expected):
    package = Message()
    package["Name"] = "example"
    for name, value in fields.items():
        # Message does not accept several lines when set.
        package._headers.append((name, value))
    assert python_license(package) == expected


def test_several_classifiers_must_all_be_allowed():
    package = Message()
    package["Name"] = "example"
    package["Classifier"] = "License :: OSI Approved :: MIT License"
    package["Classifier"] = "License :: OSI Approved :: GNU General Public License (GPL)"
    assert not fits(python_license(package), check_licenses.ALLOWED)


def test_web_packages(tmp_path):
    lock = tmp_path / "package-lock.json"
    packages = {
        "": {"name": "web"},
        "node_modules/a": {"version": "1.0.0", "license": "MIT"},
        "node_modules/a/node_modules/@b/c": {"version": "2.0.0", "dev": True},
    }
    lock.write_text(json.dumps({"packages": packages}))
    assert list(check_licenses.web(lock)) == [
        Component("a", "1.0.0", "MIT"),
        Component("@b/c", "2.0.0", None, tool=True),
    ]


@pytest.mark.parametrize(
    "components, code",
    [
        ([Component("a", "1", "MIT")], 0),
        ([Component("a", "1", "MIT"), Component("b", "2", "GPL-3.0-only")], 1),
        # The check itself does not work.
        ([], 1),
    ],
)
def test_result(monkeypatch, capsys, components, code):
    monkeypatch.setattr(check_licenses, "SOURCES", {"rust": lambda: components})
    assert check_licenses.main([]) == code
    assert ("b 2 (part of DenLab): GPL-3.0-only" in capsys.readouterr().out) is (len(components) == 2)


def test_unknown_name():
    assert check_licenses.main(["java"]) == 2
