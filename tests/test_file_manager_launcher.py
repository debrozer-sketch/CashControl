"""Integration tests for the built-in Remote Files manager launcher."""

from __future__ import annotations

from cashcontrol.builtin.file_manager_launcher import (
    builtin_file_manager_root,
)


def test_builtin_file_manager_package_available():
    assert (builtin_file_manager_root() / "gui" / "window.py").is_file()
