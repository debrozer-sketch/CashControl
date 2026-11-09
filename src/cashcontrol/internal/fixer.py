"""Исправления, которые пишут на кассу.

Какие значения и в какие строки писать — данные конкретного торговца, они и
лежат здесь. Форма исправления (``Fix``, ``FixPlan``, ``FixResult``) и точка
входа ``get_fix`` — в ``cashcontrol.core.info.fixes``.

Первый и пока единственный случай — денежный ящик: если проверка видит
``retailOnlyDrawerClose = true``, касса считает, что ящик может быть не
закрыт, и правится на ``false``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, ClassVar

from cashcontrol.core.info.collectors._psql import (
    build_write_batch_command,
    build_write_command,
    read_value,
)
from cashcontrol.core.info.fixes import Fix, FixPlan, FixResult
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

class DrawerCloseFix(Fix):
    """Денежный ящик: ``retailOnlyDrawerClose`` true → false.

    Проверка ``DrawerCloseCheck`` считает ``true`` проблемой («возможна
    ошибка Закройте денежный ящик»), то есть касса может оставить ящик
    открытым. Правится ровно одно свойство в ``catalog``.
    """

    id = "drawer_close"
    title = "Денежный ящик"

    PROPERTY_KEY = "retailOnlyDrawerClose"
    BAD_VALUE = "true"
    GOOD_VALUE = "false"

    async def _current(self, session: CashSession) -> str | None:
        return await read_value(session, self.PROPERTY_KEY)

    async def plan(self, session: CashSession) -> FixPlan | None:
        current = await self._current(session)
        if current is None:
            # Значение не прочиталось — записывать нечего: неизвестно, что
            # сейчас стоит, а значит неизвестно, что менять.
            return None
        normalized = current.strip().lower()
        if normalized != self.BAD_VALUE:
            # Уже в нужном состоянии. Повторная запись здесь была бы
            # идемпотентной, но показывать оператору план «true → false» при
            # значении false — враньё в интерфейсе.
            return None
        return self._plan(
            before=current,
            after=self.GOOD_VALUE,
            sql=build_write_command(self.PROPERTY_KEY, self.GOOD_VALUE),
        )

    async def apply(self, session: CashSession) -> FixResult:
        plan = await self.plan(session)
        if plan is None:
            current = await self._current(session)
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=current or "",
                after=current or "",
                message="исправлять нечего: значение уже корректно или не прочитано",
            )

        # Старое значение снято планом и остаётся в результате — по нему
        # изменение возвращается обратно одной тем же записью.
        # Журнал: запись на кассе отмечается отдельно от чтений, иначе через
        # месяц в логе нельзя отличить «посмотрели» от «изменили».
        logger.warning(
            f"ИСПРАВЛЕНИЕ {session.host}: {self.PROPERTY_KEY} "
            f"{plan.before} → {self.GOOD_VALUE} ({self.id})"
        )
        result = await session.exec(plan.sql)
        exit_code = getattr(result, "exit_code", None)
        if exit_code not in (0, None):
            after = await self._current(session)
            logger.error(
                f"ИСПРАВЛЕНИЕ НЕ ВЫПОЛНЕНО {session.host}: {self.id}, "
                f"код {exit_code}, значение {after}"
            )
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before,
                after=after or "",
                message="запись не выполнена, значение осталось прежним",
            )

        after = await self._current(session)
        if after is None:
            logger.error(
                f"ИСПРАВЛЕНИЕ НЕ ПОДТВЕРЖДЕНО {session.host}: {self.id}, "
                "значение не прочитано после записи"
            )
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before,
                after="",
                message="запись отправлена, но значение после неё прочитать не удалось",
            )
        if after.strip().lower() != self.GOOD_VALUE:
            logger.error(
                f"ИСПРАВЛЕНИЕ НЕ ПОДТВЕРЖДЕНО {session.host}: {self.id}, "
                f"ожидалось {self.GOOD_VALUE}, получено {after}"
            )
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before,
                after=after,
                message=f"значение не изменилось: после записи {after}",
            )
        logger.info(
            f"ИСПРАВЛЕНИЕ ПОДТВЕРЖДЕНО {session.host}: {self.id}, {after}"
        )
        return FixResult(
            fix_id=self.id,
            applied=True,
            before=plan.before,
            after=after,
            message=f"{plan.title}: {plan.before} → {after}",
        )

    async def rollback(self, session: CashSession, previous: str) -> FixResult:
        """Вернуть сохранённое значение. Тот же путь записи, без проверок."""
        sql = build_write_command(self.PROPERTY_KEY, previous)
        result = await session.exec(sql)
        exit_code = getattr(result, "exit_code", None)
        after = await self._current(session)
        ok = (
            exit_code in (0, None)
            and after is not None
            and after.strip().lower() == previous.strip().lower()
        )
        logger.warning(
            f"ОТКАТ {session.host}: {self.PROPERTY_KEY} → {previous} "
            f"({'подтверждён' if ok else 'не подтверждён'}, код {exit_code})"
        )
        return FixResult(
            fix_id=self.id,
            applied=ok,
            before=previous,
            after=after or "",
            message=(
                f"возвращено {previous}"
                if ok
                else f"откат не подтверждён: ожидалось {previous}, получено {after}"
            ),
        )


class DNSFix(Fix):
    """DNS: записать в базу кассы корпоративные резолверы.

    ``/etc/resolv.conf`` на кассе переписывает udev при событиях сети, поэтому
    запись в сам файл не переживает ни перезагрузку, ни переподключение сети:
    панель показала бы «исправлено», а проблема вернулась бы сама. Кассовое
    ПО держит резолверы в ``catalog``, поэтому правится база.

    Обе строки пишутся одной транзакцией. Отдельными командами первая
    запись прошла бы, вторая нет, и касса осталась бы с одним новым и одним
    старым адресом — состояние, о котором не сообщает ни одна из команд.

    Значения — из наших настроек площадки, а не из резолвера кассы: иначе
    исправление записало бы на кассу то же самое, что и так стоит, и
    оператор бы увидел успех без изменений.
    """

    id = "dns"
    title = "DNS"
    # Проверено на 172.18.105.97: после записи ключей /etc/resolv.conf не
    # меняется, значения появляются только после полной перезагрузки кассы.
    # Без этой строки в диалоге оператор увидел бы «исправлено» и счёл бы,
    # что резолвер уже сменился.
    effect_note = "Вступит в силу после полной перезагрузки кассы."

    # Корпоративные значения нашей компании. Позже переносятся в настройки
    # по площадкам: у разных площадок резолверы свои, и одно значение на
    # весь парк выставит неверное значение там, где оно другое.
    TARGET_VALUES: ClassVar[dict[str, str]] = {
        "DNS1": "77.88.8.8",
        "DNS2": "192.168.0.254",
    }

    async def _current(self, session: CashSession) -> dict[str, str]:
        values: dict[str, str] = {}
        for key in self.TARGET_VALUES:
            raw = await read_value(session, key)
            values[key] = raw or ""
        return values

    async def plan(self, session: CashSession) -> FixPlan | None:
        current = await self._current(session)
        wanted = self.TARGET_VALUES
        if all(current.get(k, "") == v for k, v in wanted.items()):
            # Уже записано. Показывать план «DNS1 → 77.88.8.8» при том же
            # значении — враньё в интерфейсе.
            return None
        before = ", ".join(f"{k}={current.get(k, '') or '—'}" for k in wanted)
        after = ", ".join(f"{k}={v}" for k, v in wanted.items())
        return self._plan(
            before=before,
            after=after,
            sql=build_write_batch_command(wanted),
        )

    async def apply(self, session: CashSession) -> FixResult:
        plan = await self.plan(session)
        if plan is None:
            current = await self._current(session)
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before if plan else "",
                after=", ".join(f"{k}={v}" for k, v in current.items()),
                message="исправлять нечего: нужные значения уже записаны",
            )

        logger.warning(
            f"ИСПРАВЛЕНИЕ {session.host}: {plan.before} → {plan.after} ({self.id})"
        )
        result = await session.exec(plan.sql)
        exit_code = getattr(result, "exit_code", None)
        if exit_code not in (0, None):
            after = await self._current(session)
            logger.error(
                f"ИСПРАВЛЕНИЕ НЕ ВЫПОЛНЕНО {session.host}: {self.id}, код {exit_code}"
            )
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before,
                after=", ".join(f"{k}={v}" for k, v in after.items()),
                message="запись не выполнена, значения остались прежними",
            )

        after = await self._current(session)
        mismatched = {
            k: after.get(k, "")
            for k, v in self.TARGET_VALUES.items()
            if after.get(k, "") != v
        }
        if mismatched:
            logger.error(
                f"ИСПРАВЛЕНИЕ НЕ ПОДТВЕРЖДЕНО {session.host}: {self.id}, "
                f"расхождение по {mismatched}"
            )
            return FixResult(
                fix_id=self.id,
                applied=False,
                before=plan.before,
                after=", ".join(f"{k}={v}" for k, v in after.items()),
                message=f"значения не записаны: расхождение по {', '.join(mismatched)}",
            )
        logger.info(f"ИСПРАВЛЕНИЕ ПОДТВЕРЖДЕНО {session.host}: {self.id}, {plan.after}")
        return FixResult(
            fix_id=self.id,
            applied=True,
            before=plan.before,
            after=plan.after,
            message=f"{plan.title}: {plan.before} → {plan.after}",
        )

    async def rollback(self, session: CashSession, previous: dict[str, str]) -> FixResult:
        """Вернуть снятые значения одной транзакцией."""
        payload = {k: v for k, v in previous.items() if v != ""}
        if not payload:
            return FixResult(
                fix_id=self.id,
                applied=True,
                before="",
                after="",
                message="возвращать нечего: прежние значения были пустыми",
            )
        sql = build_write_batch_command(payload)
        result = await session.exec(sql)
        exit_code = getattr(result, "exit_code", None)
        after = await self._current(session)
        ok = exit_code in (0, None) and all(
            after.get(k, "") == v for k, v in payload.items()
        )
        logger.warning(
            f"ОТКАТ {session.host}: {self.id} ({'подтверждён' if ok else 'не подтверждён'}, "
            f"код {exit_code})"
        )
        return FixResult(
            fix_id=self.id,
            applied=ok,
            before=", ".join(f"{k}={v}" for k, v in payload.items()),
            after=", ".join(f"{k}={v}" for k, v in after.items()),
            message=(
                "возвращено " + ", ".join(f"{k}={v}" for k, v in payload.items())
                if ok
                else "откат не подтверждён"
            ),
        )


FIXES: list[Fix] = [DrawerCloseFix(), DNSFix()]


def get_fix(fix_id: str) -> Fix | None:
    for fix in FIXES:
        if fix.id == fix_id:
            return fix
    return None
