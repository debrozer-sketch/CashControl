"""
OS info collector — detects operating system type and version.

Determines if cash register runs Tinycore Linux or Ubuntu.
This is critical for other collectors as they adapt behavior based on OS.

Slice 5: detection logic lives in the kernel (cc-info probe script);
the collector runs a single execute and parses KEY=VALUE fields via
the bridge (was: up to 6 sequential executes per section).

Usage:
    collector = OSInfoCollector()
    info = await collector.collect(session)
    # info = {"os_type": "tinycore", "os_version": "10.1", ...}
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.core.info.collectors._logging import log_collect_error
from cashcontrol.core.native import cashcore
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()


class OSInfoCollector:
    """
    Collects operating system information.

    Detects OS type (Tinycore/Ubuntu), version, kernel, hostname.
    """

    async def collect(self, session: CashSession) -> dict[str, str | None]:
        info: dict[str, str | None] = {
            "os_type": None,
            "os_version": None,
            "kernel": None,
            "hostname": None,
            "architecture": None,
        }

        try:
            result = await session.ssh.execute(cashcore.info_build_probe())
            if not result.success:
                log_collect_error(
                    session, "OS info collect", RuntimeError(result.stderr)
                )
                return info

            fields = cashcore.info_parse_probe(result.stdout)
            info["kernel"] = fields["kernel"]
            info["architecture"] = fields["architecture"]
            info["hostname"] = fields["hostname"]
            info["os_type"] = fields["os_type"]
            info["os_version"] = fields["os_version"]

            session.os_type = info["os_type"]
            session.os_version = info["os_version"]
            session.hostname = info["hostname"]
            logger.info(f"Detected OS on {session.host}: {info['os_type']} {info['os_version']}")

        except Exception as e:
            log_collect_error(session, "OS info collect", e)

        return info
