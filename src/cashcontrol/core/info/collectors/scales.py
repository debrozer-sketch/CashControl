"""
Scales collector.

For pos/touch/sco — reads scales XML config files.
For sco3 — reads from PostgreSQL DB (hw_property table, module=HARDWARE_SCALES).

Applicable to: all cash types
"""

from __future__ import annotations

import json as _json
import re
from typing import TYPE_CHECKING

from cashcontrol.core.aliases.alias_manager import AliasManager
from cashcontrol.core.cash_types import has_feature
from cashcontrol.core.info.collectors._db_task import wait_for_db_task
from cashcontrol.core.info.collectors._hw_batch import (
    read_hw_batch,
    usb_ids_from_batch,
)
from cashcontrol.core.info.collectors._logging import log_collect_error, logger
from cashcontrol.core.info.collectors._usb_mapper import (
    check_usb_connected,
    load_usb_mapping,
    lookup_device_by_path,
)

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession



# Possible XML config paths for scales
_XML_PATHS = [
    "/home/tc/storage/crystal-cash/config/plugins/scales-shtrih-config.xml",
    "/home/tc/storage/crystal-cash/config/plugins/scales-massa-config.xml",
    "/home/tc/storage/crystal-cash/config/plugins/scales-config.xml",
]

# Ключи секций батча (кусок 6): порядок паритетен _XML_PATHS.
_SECTION_KEYS = ("scales_shtrih", "scales_massa", "scales")

# SCO3 DB query
_SCO3_QUERY = """
SELECT DISTINCT value
FROM public.hw_property
WHERE module = 'HARDWARE_SCALES' AND key LIKE 'scales_%';
"""


class ScalesCollector:
    """Collects scales (weighing scales) configuration."""

    async def collect(self, session: CashSession) -> dict[str, object]:
        """
        Collect scales info.

        Returns:
            Dict with:
                scales: list of dicts:
                    {
                        "name":      "Весы Штрих-Слим",
                        "port":      "/dev/usbSV1fc9P80a3",
                        "connected": True | False | None,
                    }
                scales_error: error message or None
        """
        info: dict[str, object] = {
            "scales": [],
            "scales_error": None,
        }

        mapping = load_usb_mapping("scale")

        try:
            # Один execute на коллектор (кусок 6): все варианты scales-XML
            # и USB-дерево приходят батчем.
            sections = await read_hw_batch(session)
            found_ids = usb_ids_from_batch(sections)

            if has_feature(session, "scales_from_db"):
                port_values = await self._collect_from_db(session)
            else:
                port_values = self._ports_from_sections(sections)

            from cashcontrol.core.info.info_manager import InfoField

            scales = []
            fields: list[InfoField] = []
            for port in port_values:
                name, device_info = lookup_device_by_path(port, mapping)
                connected = await check_usb_connected(
                    session, device_info, found_ids=found_ids
                )
                scales.append(
                    {"name": name, "port": port, "connected": connected}
                )
                vid_pid = None
                if device_info:
                    ids = device_info.get("usb_ids", [])
                    if ids:
                        vid_pid = ids[0]
                        parts = vid_pid.split(":")
                        if len(parts) == 2:
                            alias_key = AliasManager.usb_key(parts[0], parts[1])
                            fields.append(InfoField(
                                key=f"scale_{port}",
                                label="Весы",
                                value=name,
                                alias_key=alias_key,
                                builtin_value=name,
                            ))

            info["scales"] = scales
            if fields:
                info["_fields"] = fields

        except Exception as e:
            info["scales_error"] = str(e)
            log_collect_error(session, "scales info collect", e)

        return info

    def _ports_from_sections(self, sections: dict[str, str]) -> list[str]:
        """Порты из секций батча; порядок вариантов паритетен _XML_PATHS:
        первый файл с портами выигрывает."""
        for key in _SECTION_KEYS:
            xml = sections.get(key, "")
            if not xml.strip():
                continue

            ports = re.findall(
                r'<property\s+key\s*=\s*"port"\s+value\s*=\s*"([^"]*)"',
                xml,
            )
            if ports:
                seen: set[str] = set()
                unique: list[str] = []
                for p in ports:
                    if p and p not in seen:
                        seen.add(p)
                        unique.append(p)
                return unique

        return []

    async def _collect_from_db(self, session: CashSession) -> list[str]:
        """Read scales ports from hw_property table (sco3)."""
        await wait_for_db_task(session)
        if session.db is None:
            # БД не настроена или не подключилась — секция пустая, а не
            # AttributeError в журнале под видом «запрос не удался».
            return []
        try:
            rows = await session.db.execute(_SCO3_QUERY)
        except Exception as e:
            logger.warning(f"DB scales query failed on {session.host}: {e}")
            return []

        ports: set[str] = set()
        for row in rows:
            try:
                data = _json.loads(row[0])
                port = data.get("port")
                if port:
                    ports.add(port)
            except (_json.JSONDecodeError, TypeError, IndexError):
                pass

        return list(ports)
