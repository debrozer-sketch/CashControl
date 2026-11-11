"""HW-коллекторы на kernel-батче: один exec, usb из батча, деградация."""

from __future__ import annotations

from types import SimpleNamespace
from typing import Any

import pytest

from cashcontrol.core.info.collectors import _hw_batch
from cashcontrol.core.info.collectors._usb_mapper import check_usb_connected
from cashcontrol.core.info.collectors.barcode_scanner import (
    BarcodeScannerCollector,
)
from cashcontrol.core.info.collectors.customer_display import (
    CustomerDisplayCollector,
)
from cashcontrol.core.info.collectors.keyboard import KeyboardCollector
from cashcontrol.core.info.collectors.scales import ScalesCollector

cashcore = pytest.importorskip("cashcontrol.core.native.cashcore")

KB_XML = (
    '<settings xmlns="http://crystals.ru/cash/settings">'
    '<property key="model">'
    '<property key="localizedName" value="ШК2008-РФ"/>'
    "</property></settings>"
)
DISPLAY_XML = '<property key="port" value="/dev/ttyS1"/>'
SCANNER_XML = (
    '<property key="port" value="/dev/usbSV05e0P1701"/>'
    '<property key="port" value="/dev/ttyS2"/>'
)
SCALES_SHTRIH_XML = '<property key="port" value="/dev/usbSV1fc9P80a3"/>'


def _batch_output(
    *,
    keyboard: str = "",
    display: str = "",
    scanner: str = "",
    scales_shtrih: str = "",
    scales_massa: str = "",
    scales: str = "",
    usb: str = "",
) -> str:
    parts = []
    for key, content in (
        ("keyboard", keyboard),
        ("display", display),
        ("scanner", scanner),
        ("scales_shtrih", scales_shtrih),
        ("scales_massa", scales_massa),
        ("scales", scales),
        ("usb", usb),
    ):
        parts.append(f"===CC4HW:{key}===\n{content}")
    parts.append("===CC4HW:END===")
    return "\n".join(parts)


class _FakeSSH:
    def __init__(self, output: str, *, fail: bool = False) -> None:
        self.commands: list[str] = []
        self.output = output
        self.fail = fail
        self.is_closing = False

    async def execute(self, command: str, **_kw) -> Any:
        self.commands.append(command)
        if self.fail:
            raise RuntimeError("transport: connection dropped")
        return SimpleNamespace(success=True, stdout=self.output, stderr="")


def _session(ssh: _FakeSSH) -> SimpleNamespace:
    return SimpleNamespace(host="10.0.0.5", ssh=ssh, closing=False)


class TestReadHwBatch:
    async def test_single_execute_parses_sections(self) -> None:
        ssh = _FakeSSH(
            _batch_output(keyboard=KB_XML, usb="05e0:1701"),
        )
        sections = await _hw_batch.read_hw_batch(_session(ssh))
        assert len(ssh.commands) == 1
        assert sections["keyboard"] == KB_XML
        assert sections["usb"] == "05e0:1701"

    async def test_execute_failure_gives_empty_dict(self) -> None:
        ssh = _FakeSSH("", fail=True)
        sections = await _hw_batch.read_hw_batch(_session(ssh))
        assert sections == {}

    async def test_unsuccessful_result_gives_empty_dict(self) -> None:
        ssh = _FakeSSH("")

        async def _fail(*_a, **_kw) -> Any:
            return SimpleNamespace(success=False, stdout="", stderr="boom")

        ssh.execute = _fail  # type: ignore[method-assign]
        assert await _hw_batch.read_hw_batch(_session(ssh)) == {}

    def test_python_keys_match_kernel(self) -> None:
        output = _batch_output(usb="05e0:1701")
        parsed = cashcore.info_parse_hw_batch(output)
        assert set(_hw_batch.HW_KEYS) == set(parsed)


class TestKeyboardCollector:
    async def test_single_execute_model_from_batch(self) -> None:
        ssh = _FakeSSH(_batch_output(keyboard=KB_XML))
        info = await KeyboardCollector().collect(_session(ssh))
        assert len(ssh.commands) == 1
        assert info == {
            "keyboard_model": "ШК2008-РФ",
            "keyboard_skipped": None,
            "keyboard_error": None,
        }

    async def test_missing_section_same_error(self) -> None:
        ssh = _FakeSSH(_batch_output())
        info = await KeyboardCollector().collect(_session(ssh))
        assert info["keyboard_error"] == "Файл конфигурации не найден"
        assert info["keyboard_model"] is None

    async def test_execute_failure_not_fatal(self) -> None:
        ssh = _FakeSSH("", fail=True)
        info = await KeyboardCollector().collect(_session(ssh))
        assert info["keyboard_model"] is None
        assert info["keyboard_error"] == "Файл конфигурации не найден"


class TestCustomerDisplayCollector:
    async def test_single_execute_com_port(self) -> None:
        ssh = _FakeSSH(_batch_output(display=DISPLAY_XML))
        info = await CustomerDisplayCollector().collect(_session(ssh))
        assert len(ssh.commands) == 1
        assert info["display_port"] == "COM2 (Штрих-Т)"
        assert info["display_port_raw"] == "/dev/ttyS1"

    async def test_missing_section_same_error(self) -> None:
        ssh = _FakeSSH(_batch_output())
        info = await CustomerDisplayCollector().collect(_session(ssh))
        assert info["display_error"] == "Файл конфигурации не найден"


class TestBarcodeScannerCollector:
    async def test_single_execute_usb_from_batch(self, monkeypatch) -> None:
        monkeypatch.setattr(
            "cashcontrol.core.info.collectors.barcode_scanner"
            ".load_usb_mapping",
            lambda _t: {
                "Zebra DS2208": {
                    "device_paths": ["/dev/usbSV05e0P1701"],
                    "usb_ids": ["SV05e0P1701"],
                },
            },
        )
        ssh = _FakeSSH(
            _batch_output(
                scanner=SCANNER_XML,
                # на кассе физически есть только первый сканер
                usb="05e0:1701\n0d3a:0c27\n",
            )
        )
        info = await BarcodeScannerCollector().collect(_session(ssh))
        # один exec: и XML, и usb-дерево пришли батчем
        assert len(ssh.commands) == 1
        scanners = info["scanners"]
        assert [s["port"] for s in scanners] == [
            "/dev/usbSV05e0P1701",
            "/dev/ttyS2",
        ]
        assert scanners[0] == {
            "name": "Zebra DS2208",
            "port": "/dev/usbSV05e0P1701",
            "connected": True,
        }
        assert scanners[1] == {
            "name": "COM3",
            "port": "/dev/ttyS2",
            "connected": None,
        }

    async def test_missing_section_empty_list(self) -> None:
        ssh = _FakeSSH(_batch_output())
        info = await BarcodeScannerCollector().collect(_session(ssh))
        assert len(ssh.commands) == 1
        assert info["scanners"] == []


class TestScalesCollector:
    async def test_first_with_ports_wins(self, monkeypatch) -> None:
        monkeypatch.setattr(
            "cashcontrol.core.info.collectors.scales.load_usb_mapping",
            lambda _t: {},
        )
        ssh = _FakeSSH(
            _batch_output(
                scales_shtrih="",
                scales_massa=(
                    '<property key="port" value="/dev/ttyS4"/>'
                ),
            )
        )
        info = await ScalesCollector().collect(_session(ssh))
        assert len(ssh.commands) == 1
        assert [s["port"] for s in info["scales"]] == ["/dev/ttyS4"]
        assert info["scales"][0]["name"] == "COM5"


class TestCheckUsbConnected:
    async def test_backward_compat_executes_usb_command(self) -> None:
        ssh = _FakeSSH("05E0:1701\n")
        device = {"usb_ids": ["05e0:1701"]}
        connected = await check_usb_connected(_session(ssh), device)
        assert len(ssh.commands) == 1
        assert connected is True

    async def test_found_ids_skips_execute(self) -> None:
        ssh = _FakeSSH("should not be read\n")
        device = {"usb_ids": ["SV05e0P1701"]}
        connected = await check_usb_connected(
            _session(ssh), device, found_ids={"05e0:1701"}
        )
        assert len(ssh.commands) == 0
        assert connected is True

    async def test_found_ids_miss_is_false(self) -> None:
        ssh = _FakeSSH("")
        device = {"usb_ids": ["05e0:9999"]}
        connected = await check_usb_connected(
            _session(ssh), device, found_ids={"05e0:1701"}
        )
        assert len(ssh.commands) == 0
        assert connected is False
