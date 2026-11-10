"""Мост cashcore info: probe-скрипт и разбор."""

import pytest

cashcore = pytest.importorskip("cashcontrol.core.native.cashcore")


class TestProbe:
    def test_functions_exported(self) -> None:
        assert hasattr(cashcore, "info_build_probe")
        assert hasattr(cashcore, "info_parse_probe")

    def test_script_is_shell(self) -> None:
        script = cashcore.info_build_probe()
        assert "uname -r" in script
        assert "CPU_CORES" in script

    def test_parse_full_output(self) -> None:
        fields = cashcore.info_parse_probe(
            "KERNEL=4.14.10-tinycore\n"
            "ARCHITECTURE=i686\n"
            "HOSTNAME=register-01\n"
            "OS_TYPE=tinycore\n"
            "OS_VERSION=10.1\n"
            "CPU_MODEL=Intel i5\n"
            "CPU_CORES=4\n"
        )
        assert fields["kernel"] == "4.14.10-tinycore"
        assert fields["os_type"] == "tinycore"
        assert fields["cpu_cores"] == "4"

    def test_parse_empty_is_none_fields(self) -> None:
        fields = cashcore.info_parse_probe("")
        assert fields["kernel"] is None
        assert fields["os_type"] is None
        assert len(fields) == 7
