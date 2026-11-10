"""CPU info collector — collects CPU information.

Slice 5: same kernel probe script as os_info (one execute), cpu fields
parsed via the bridge.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.core.info.collectors._logging import log_collect_error
from cashcontrol.core.native import cashcore
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

class CPUInfoCollector:
    """Collects CPU information."""

    async def collect(self, session: CashSession) -> dict[str, str | None]:
        """Collect CPU info."""
        info = {"cpu_model": None, "cpu_cores": None}

        try:
            result = await session.ssh.execute(cashcore.info_build_probe())
            if not result.success:
                log_collect_error(
                    session, "CPU info collect", RuntimeError(result.stderr)
                )
                return info

            fields = cashcore.info_parse_probe(result.stdout)
            info["cpu_model"] = fields["cpu_model"]
            info["cpu_cores"] = fields["cpu_cores"]

        except Exception as e:
            log_collect_error(session, "CPU info collect", e)

        return info
