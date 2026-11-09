"""Сборщики строк для внутренних секций.

Подписи строк этих секций отличаются от имён полей, поэтому у каждой свой
сборщик. Сами подписи — данные конкретного торговца, и вместе с секциями они
уходят в публичную сборку.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.core.info.sections import SectionRenderer

if TYPE_CHECKING:
    from cashcontrol.core.info.info_manager import InfoField, InfoSection


def _fr_items(section: InfoSection) -> list[InfoField]:
    from cashcontrol.core.info.info_manager import InfoField

    d = section.data
    port = d.get("fr_port")
    err = d.get("fr_error")
    if port:
        return [InfoField("fr_port", "ФР подключён", str(port))]
    elif err:
        return [InfoField("fr_error", "ФР", err)]
    return []


def _bank_items(section: InfoSection) -> list[InfoField]:
    from cashcontrol.core.info.info_manager import InfoField

    d = section.data
    port = d.get("bank_port")
    err = d.get("bank_error")
    if port:
        usb_note = " (EnableUSB)" if d.get("bank_usb_mode") == "1" else ""
        return [InfoField("bank_port", "Банк", f"{port}{usb_note}")]
    elif err:
        return [InfoField("bank_error", "Банк", err)]
    return []


def _dns_items(section: InfoSection) -> list[InfoField]:
    from cashcontrol.core.info.info_manager import InfoField

    servers: list = section.data.get("dns_servers") or []
    if servers:
        return [
            InfoField("dns_servers", "DNS", ", ".join(str(s) for s in servers))
        ]
    return []


def _loymax_items(section: InfoSection) -> list[InfoField]:
    from cashcontrol.core.info.info_manager import InfoField

    d = section.data
    login = d.get("loymax_login")
    err = d.get("loymax_error")
    if login:
        return [InfoField("loymax_login", "Loymax", str(login))]
    elif err:
        return [InfoField("loymax_error", "Loymax", err)]
    return []


def _qrid_items(section: InfoSection) -> list[InfoField]:
    from cashcontrol.core.info.info_manager import InfoField

    d = section.data
    qrid = d.get("qrid")
    err = d.get("qrid_error")
    if qrid:
        return [InfoField("qrid", "QRID", str(qrid))]
    elif err:
        return [InfoField("qrid_error", "QRID", err)]
    return []


def register(target: dict[str, SectionRenderer]) -> None:
    """Отдать свои сборщики реестру секций."""
    target.update(
        {
            "fiscal_printer": SectionRenderer(_fr_items),
            "bank_terminal": SectionRenderer(_bank_items),
            "dns": SectionRenderer(_dns_items),
            "loymax": SectionRenderer(_loymax_items),
            "qrid": SectionRenderer(_qrid_items, needs_feature_gate=True),
        }
    )


__all__ = ["register"]
