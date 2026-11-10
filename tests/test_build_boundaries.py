"""Границы сборки: приватные ключи и внутренние документы не уезжают в дистрибутив.

`_soft_ignore` отвечает за то, что попадает в portable-сборку и инсталлятор
из `soft/`, а `copy_user_content` — за копию `docs/`. Публичный вариант сборки
обязан вести себя как экспортёр исходников (`export_public_source.py`):
внутренних документов и приватных ключей там нет.

Тест живёт здесь, а не рядом со скриптом, потому что `testpaths` в
`pyproject.toml` указывает только на `tests/`.
"""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest

SCRIPT = (
    Path(__file__).resolve().parent.parent / "scripts" / "build_dist.py"
)


def _load():
    spec = importlib.util.spec_from_file_location("build_dist_boundaries", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_soft_ignore_never_ships_private_keys(tmp_path):
    """Приватный ключ PuTTY не должен попадать в dist и инсталлятор."""
    module = _load()
    names = ["kitty.exe", "kitty.ini", "tc-key.ppk", "old-host.ppk", "README.txt"]
    ignored = set(module._soft_ignore(str(tmp_path), names))
    assert {"tc-key.ppk", "old-host.ppk"} <= ignored
    assert ignored.isdisjoint({"kitty.exe", "README.txt"})


def test_soft_ignore_keeps_user_data_out(tmp_path):
    module = _load()
    names = ["SshHostKeys", "Sessions", "Proxies", "reinstall",
             "kitty.ini", "PUTTY.RND", "cc-updater.exe"]
    assert set(module._soft_ignore(str(tmp_path), names)) == set(names)


@pytest.mark.parametrize("variant,docs_expected", [
    ("public", False),
    ("department", True),
])
def test_docs_copy_follows_variant_boundary(tmp_path, monkeypatch, variant,
                                            docs_expected):
    """Публичная сборка без docs/, как и публичный экспорт исходников."""
    module = _load()
    root = tmp_path / "repo"
    out = tmp_path / "dist"
    out.mkdir()
    root.mkdir()
    (root / "version.txt").write_text("3.8.6", encoding="utf-8")
    docs = root / "docs"
    docs.mkdir()
    (docs / "CHECKLIST.md").write_text("x", encoding="utf-8")
    monkeypatch.setattr(module, "REPO_ROOT", root)
    module.copy_user_content(out, variant)
    assert (out / "docs" / "CHECKLIST.md").exists() is docs_expected
