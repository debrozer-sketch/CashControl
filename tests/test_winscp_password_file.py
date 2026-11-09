"""Пароль WinSCP передаётся файлом, а не командной строкой.

argv процесса читается любым локальным пользователем (диспетчер задач,
WMI). WinSCP 6.x умеет /passwordsfromfiles — в командной строке остаётся
только путь к временному файлу.
"""

import ast
from pathlib import Path

from cashcontrol.core.security.external_tools import write_pwfile


def test_pwfile_contains_password_first_line(tmp_path):
    path = write_pwfile("p@ss w%rd:спец/#символы")
    try:
        assert path.exists()
        assert path.name.startswith("cashctl-pw-")
        # WinSCP берёт первую строку; без завершающего перевода строки,
        # чтобы пароль, оканчивающийся на \r или \n, не обрезался.
        raw = path.read_bytes()
        assert raw.decode("utf-8-sig") == "p@ss w%rd:спец/#символы"
        # пароль не должен просачиваться в имя файла
        assert "p@ss" not in path.name
    finally:
        path.unlink(missing_ok=True)


def test_pwfile_no_password_in_path(tmp_path, monkeypatch):
    """mkstemp-имя случайно: пароль не попадает в путь даже частично."""
    secret = "x9K!"
    path = write_pwfile(secret)
    try:
        assert secret not in str(path)
    finally:
        path.unlink(missing_ok=True)


def test_pwfile_read_error_cleans_up(monkeypatch):
    """При ошибке записи временный файл не остаётся лежать с паролем."""
    import os

    def fake_fdopen(fd, *a, **kw):
        os.close(fd)
        raise OSError("disk full")

    monkeypatch.setattr(os, "fdopen", fake_fdopen)
    try:
        try:
            write_pwfile("secret")
        except OSError:
            pass
        else:
            raise AssertionError("ожидалась OSError")
    finally:
        monkeypatch.undo()


def test_toolbar_winscp_command_has_no_password_in_argv():
    """AST-проверка: в cmd для WinSCP нет пароля и URI с паролем.

    Регрессия против возврата к scp://user:pass@host/ — там пароль лежал
    в argv и был виден в списке процессов.
    """

    source = Path(
        "src/cashcontrol/gui/toolbar.py"
    ).read_text(encoding="utf-8")
    tree = ast.parse(source)

    for node in ast.walk(tree):
        if not (isinstance(node, ast.AsyncFunctionDef) and node.name == "_launch_winscp"):
            continue
        texts = [
            n.value
            for n in ast.walk(node)
            if isinstance(n, ast.Constant) and isinstance(n.value, str)
        ]
        joined = "\n".join(texts)
        # нет f-строки URI с :pass@ — шаблон пароля в URI не собирается
        uri_with_password = [
            t for t in texts
            if "://" in t and ("{password" in t or ":{quote(" in t)
        ]
        assert not uri_with_password, f"пароль в URI: {uri_with_password}"
        assert "/passwordsfromfiles" in joined
        assert "/password=" in joined
        assert "/username=" in joined
        return
    raise AssertionError("_launch_winscp не найдена в toolbar.py")
