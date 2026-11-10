"""Экспорт исходников для публичного репозитория.

Приватная копия и публичная расходятся намеренно. В публичной нет внутренних
сборщиков, диагностики с названиями банков, рабочего регламента с адресами касс
и личных правил работы. Граница проходит по каталогу ``cashcontrol.internal``
и по спискам ниже.

Списки живут здесь, а не в голове: однажды разъехавшееся с исходниками
исключение молча утечёт в публичный репозиторий, и заметить это можно будет
только через год.

Проверка результата — тесты в выгруженном дереве: ``pytest`` обязан быть зелёным
там, где нет внутренних модулей. Тест, который без них не проходит, исключается
автоматически.
"""

from __future__ import annotations

import argparse
import re
import shutil
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# Каталоги, которых в публичном дереве нет вовсе.
SKIP_DIRS = {
    ".superpowers",
    ".git",
    ".pytest_cache",
    ".ruff_cache",
    ".venv",
    "data",
    "logs",
    "dist",
    "dev",
    "ai",
    "backups",
    # Граница сборок: внутренние сборщики, проверки и исправления.
    "src/cashcontrol/internal",
    # Рабочие документы отдела: адреса стендов, целевые значения, названия
    # банков. Для внешнего читателя бесполезны и неуместны.
    "docs",
    # Вендоренные бинарники (KiTTY, WinSCP) и приватные ключи (*.ppk).
    # Публичный репозиторий живёт без них, а ключ не должен покидать
    # рабочую машину ни в каком виде.
    "soft",
}

# Файлы, которые не имеют отношения к программе.
SKIP_FILES = {
    # Личные правила работы с агентом, а не документация проекта.
    "AGENTS.md",
    # Сам инструмент выгрузки: он описывает, что и почему скрывается, то есть
    # перечисляет скрытое.
    "scripts/export_public_source.py",
    # Проверяет маппинг USB из рабочего каталога. Каталога data/ в репозитории
    # нет и быть не может — он в .gitignore и создаётся при первом запуске, —
    # поэтому на свежем клоне этот тест не проходит никогда.
    "tests/test_usb_mapping_cache.py",
}

# Правила определения оборудования для сборщиков, которых в публичной сборке
# нет: DNS, фискальный регистратор, Loymax.
SKIP_TOMLS = {
    "collectors/_builtin_dns.toml",
    "collectors/_builtin_fiscal_printer.toml",
    "collectors/_builtin_loymax.toml",
}

# Признаки внутренних данных. По ним отсеиваются тесты и правится тип кассы.
INTERNAL_MARKERS = (
    "cashcontrol.internal",
    "Loymax",
    "loymax",
    "QRID",
    "qrid",
    "Газпром",
    "Сбербанк",
    "DNSFix",
    "DrawerCloseFix",
    "retailOnlyDrawerClose",
    "payment_ranks",
    "drawer_close",
    "fiscal_printer",
    "bank_terminal",
    "dns_info",
)

# Ключи возможностей типа кассы, которыми пользуются только внутренние
# сборщики и проверки. Без них публичный тип кассы описывает то же самое.
INTERNAL_FEATURES = ("qrid", "fiscal_register", "drawer_close", "payment_ranks")

COPY_EXT = {".py", ".md", ".toml", ".json", ".txt", ".iss", ".bat", ".ps1",
            ".sh", ".ico", ".yml", ".yaml"}


def _is_internal(text: str) -> bool:
    return any(marker in text for marker in INTERNAL_MARKERS)


def _strip_features(path: Path) -> bool:
    """Убрать внутренние ключи возможностей из bundled-описания типа кассы."""
    if not path.is_file():
        return False
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    kept = [ln for ln in lines
            if not any(f'"{f}"' in ln for f in INTERNAL_FEATURES)]
    if len(kept) == len(lines):
        return False
    path.write_text("".join(kept), encoding="utf-8")
    return True


def _should_skip_file(rel: Path) -> bool:
    if rel.as_posix() in SKIP_FILES or rel.as_posix() in SKIP_TOMLS:
        return True
    if rel.suffix not in {".py", ".md", ".toml"}:
        return False
    # Тест без внутренних модулей не пройдёт: он проверяет то, чего в
    # публичной сборке нет. Такие отсеиваются по содержимому, а не по имени.
    if rel.parts and rel.parts[0] == "tests":
        try:
            return _is_internal(rel.read_text(encoding="utf-8"))
        except OSError:
            return False
    return False


def export(target: Path) -> tuple[int, int, int]:
    if target.exists():
        # Выгрузка начинается с очистки каталога, и каталог с историей git
        # внутри был бы уничтожен вместе с ней. На это уже наступали:
        # подготовленную к отправке копию свалило, и её пришлось
        # восстанавливать повторным клонированием.
        if (target / ".git").exists():
            raise SystemExit(
                f"ERROR: {target} is a git repository; pick an empty directory"
            )
        shutil.rmtree(target)
    copied = skipped = patched = 0

    def ignore(_dir, names):
        nonlocal skipped
        out = []
        for name in names:
            rel = (Path(_dir) / name).resolve().relative_to(REPO_ROOT).as_posix()
            if (Path(_dir) / name).is_dir() and rel in SKIP_DIRS:
                skipped += 1
                out.append(name)
            elif _should_skip_file(Path(rel)):
                skipped += 1
                out.append(name)
        return out

    shutil.copytree(REPO_ROOT, target, ignore=ignore)
    copied = sum(1 for _ in target.rglob("*") if _.is_file())

    for path in target.rglob("*.py"):
        rel = path.relative_to(target).as_posix()
        if _should_skip_file(Path(rel)):
            path.unlink()
            skipped += 1
    for path in target.rglob("*.md"):
        if _is_internal(path.read_text(encoding="utf-8", errors="ignore")):
            path.unlink()
            skipped += 1

    bundled = target / "src" / "cashcontrol" / "core" / "cash_types" / "bundled"
    if bundled.is_dir():
        for toml in bundled.glob("*.toml"):
            if _strip_features(toml):
                patched += 1

    return copied, skipped, patched


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path,
                        help="каталог для выгрузки; должен быть пустым")
    args = parser.parse_args()

    target = args.target.resolve()
    if REPO_ROOT == target or REPO_ROOT in target.parents:
        print(f"ERROR: target inside the repo: {target}", file=sys.stderr)
        return 1

    copied, skipped, patched = export(target)
    print(f"exported to {target}")
    print(f"  files: {copied}, excluded: {skipped}, patched: {patched}")
    return 0


if __name__ == "__main__":
    sys.exit(main())