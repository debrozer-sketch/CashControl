"""Общий хелпер логирования сбоев коллекторов.

При штатном закрытии вкладки SSH-транспорт рвётся, и летящие в этот
момент команды падают с ChannelOpenError/ConnectionLost. Это следствие
нашего же действия, а не сбой кассы: такие ошибки логируются одной
строкой INFO, без ERROR и стека.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()


def is_session_closing(session: CashSession) -> bool:
    ssh = getattr(session, "ssh", None)
    return ssh is not None and bool(ssh.is_closing)


def log_collect_error(session: CashSession, what: str, error: Exception) -> None:
    """ERROR для реального сбоя, INFO при закрытии вкладки."""
    if is_session_closing(session):
        logger.info(
            f"Collect cancelled: closing [host={session.host}] {what} ({error})"
        )
    else:
        logger.error(f"{what} failed on {session.host}: {error}")
