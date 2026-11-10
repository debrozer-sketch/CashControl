"""Миксин исправлений: подтверждение и применение фиксов из панели проблем.

Поток жёсткий по порядку: клик по кнопке сначала готовит план (asyncio),
затем подтверждение возвращается в Qt через singleShot — confirm нельзя
звать из asyncio-потока поверх Qt-цикла.
"""

from __future__ import annotations

import asyncio
import logging
from typing import TYPE_CHECKING

from PySide6.QtCore import QTimer

from cashcontrol.gui import feedback
from cashcontrol.gui.notification_manager import Level
from cashcontrol.infrastructure.task_runner import spawn

if TYPE_CHECKING:
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    _Base = CashSessionWidget
else:
    _Base = object

logger = logging.getLogger("cashcontrol.gui.cash_session_widget")


class FixFlowMixin(_Base):
    """Методы потока исправлений; всё состояние живёт в CashSessionWidget."""

    # ── Исправления ──────────────────────────────────────────────────────

    def _on_fix_requested(self, check_id: str) -> None:
        """Оператор нажал «Исправить»: сначала план, потом подтверждение.

        Слот Qt, поэтому модальный диалог здесь и только здесь: ``confirm``
        внутри asyncio-колбэка роняет вложенный Qt-цикл. Сам план считается
        в задаче, а показ диалога возвращается в Qt через ``singleShot``.
        """
        if self._fix_busy:
            feedback.notify(
                "Исправление уже выполняется, дождитесь окончания",
                level=Level.WARNING,
                title=self._ip,
                parent=self,
            )
            return
        self._fix_busy = True
        spawn(self._prepare_fix(check_id))

    async def _prepare_fix(self, check_id: str) -> None:
        from cashcontrol.core.info.fixes import FixPlan, get_fix

        try:
            fix = get_fix(check_id)
            if fix is None:
                self._fix_busy = False
                return
            if self._session is None or not self._session.is_connected:
                self._fix_busy = False
                feedback.notify(
                    "Нет подключения к кассе: значение не изменено",
                    level=Level.ERROR,
                    title=fix.title,
                    parent=self,
                )
                return

            plan: FixPlan | None = await fix.plan(self._session)
        except asyncio.CancelledError:
            # Отмена (shutdown вкладки/приложения) пробрасывается как
            # есть: finally-блоки выше по стеку обязаны выполниться.
            raise
        except Exception as exc:
            # Без этой ветки _fix_busy застревал в True навсегда: план
            # упал (SSH, psql), исключение уходит в журнал spawn-а, а все
            # кнопки «Исправить» на вкладке блокировались до её
            # пересоздания.
            logger.exception(f"Не удалось подготовить план {check_id} на {self._ip}")
            self._fix_busy = False
            feedback.notify(
                f"План исправления не подготовлен: {exc}"[:150],
                level=Level.ERROR,
                title=self._ip,
                parent=self,
            )
            return

        if plan is None:
            self._fix_busy = False
            feedback.notify(
                f"{fix.title}: исправлять нечего, значение уже корректно "
                "или его не удалось прочитать",
                level=Level.INFO,
                title=self._ip,
                parent=self,
            )
            return

        self._fix_plan = plan
        self._fix_id = check_id
        # Диалог — уже на Qt-стороне, из задачи не показываем.
        QTimer.singleShot(0, self._confirm_fix)

    def _confirm_fix(self) -> None:
        plan = self._fix_plan
        if plan is None:
            self._fix_busy = False
            return
        text = (
            f"Касса {self._ip}\n\n"
            f"будет: {plan.after}\n"
            f"сейчас: {plan.before}\n\n"
            "Значение записывается в базу кассы. Отменить это можно только "
            "повторной записью прежнего значения."
        )
        if plan.effect:
            text += f"\n\n{plan.effect}"
        yes = feedback.confirm(
            plan.title,
            text,
            parent=self,
            destructive=True,
            yes_text="Записать",
        )
        if not yes:
            self._fix_busy = False
            self._fix_plan = None
            return
        spawn(self._apply_fix(self._fix_id, plan.before))

    async def _apply_fix(self, check_id: str, previous: str) -> None:
        from cashcontrol.core.info.fixes import get_fix

        fix = get_fix(check_id)
        try:
            if fix is None or self._session is None:
                return
            result = await fix.apply(self._session)
            if result.applied:
                # Записано — не значит вступило в силу. У DNS значения
                # подхватываются кассой только при загрузке, и без оговорки
                # оператор перезагрузит кассу ночью, а не сейчас.
                message = result.message
                if fix.effect_note:
                    message = f"{message}\n{fix.effect_note}"
                feedback.notify(
                    message,
                    level=Level.SUCCESS,
                    title=fix.title,
                    parent=self,
                )
                # Панели перечитываются принудительно: после записи прежний
                # снимок показывал бы и проблему, и старое значение рядом.
                await self.load_info(force=True)
            else:
                feedback.notify(
                    result.message,
                    level=Level.ERROR,
                    title=fix.title,
                    parent=self,
                )
        except Exception as exc:
            logger.error(f"Исправление {check_id} на {self._ip} сорвалось: {exc}")
            feedback.notify(
                f"исправление не выполнено: {exc}",
                level=Level.ERROR,
                title=self._ip,
                parent=self,
            )
        finally:
            self._fix_busy = False
            self._fix_plan = None
