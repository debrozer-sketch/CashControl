"""Мост cashcore: минимальный контракт видимости ядра из Python."""

from __future__ import annotations


def test_core_version_visible():
    from cashcontrol.core.native import cashcore

    v = cashcore.core_version()
    assert v and v[0].isdigit()
