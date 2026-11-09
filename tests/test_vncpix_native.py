"""Нативный конвертер vncpix против numpy-эталона vnc_worker.

Оба пути обязаны давать побайтово одинаковый результат на случайных
данных: расхождение сломало бы либо картинку VNC, либо фолбэк-сценарий
окружений без собранного .pyd.
"""

from __future__ import annotations

import random

import pytest

from cashcontrol.builtin.vnc import vnc_worker as vw


def _numpy_reference(raw: bytes, width: int, height: int, bpp: int, palette):
    import numpy as np

    pixel_count = width * height
    if bpp == 32:
        return raw
    if bpp == 16:
        values = np.frombuffer(raw, dtype="<u2", count=pixel_count).astype(
            np.uint32, copy=False
        )
        red5 = (values >> 11) & 0x1F
        green6 = (values >> 5) & 0x3F
        blue5 = values & 0x1F
        red = (red5 << 3) | (red5 >> 2)
        green = (green6 << 2) | (green6 >> 4)
        blue = (blue5 << 3) | (blue5 >> 2)
        packed = blue | (green << 8) | (red << 16) | np.uint32(0xFF000000)
        return packed.astype("<u4", copy=False).tobytes()
    if bpp == 8:
        palette_np = np.asarray(palette, dtype=np.uint8)
        indexes = np.frombuffer(raw, dtype=np.uint8, count=pixel_count)
        rgb = palette_np[indexes]
        result = np.empty((pixel_count, 4), dtype=np.uint8)
        result[:, 0] = rgb[:, 2]
        result[:, 1] = rgb[:, 1]
        result[:, 2] = rgb[:, 0]
        result[:, 3] = 0xFF
        return result.tobytes()
    raise AssertionError(bpp)


def _worker_with_palette(palette):
    """Экземпляр воркера без запуска потока — только state для конвертера."""
    worker = vw._VNCWorker.__new__(vw._VNCWorker)
    worker._palette = list(palette)
    return worker


def _random_bytes(count: int, seed: int = 1) -> bytes:
    rng = random.Random(seed)
    return bytes(rng.randrange(256) for _ in range(count))


NATIVE = pytest.mark.skipif(
    vw._native_converter is None,
    reason="vncpix.pyd не собран (cargo build --release)",
)


@NATIVE
def test_native_matches_numpy_rgb565():
    worker = _worker_with_palette([])
    raw = _random_bytes(4096 * 2)
    native = worker._to_rgba32(raw, 64, 64, 16)
    reference = _numpy_reference(raw, 64, 64, 16, [])
    assert native == reference


@NATIVE
def test_native_matches_numpy_indexed():
    rng = random.Random(2)
    palette = [(rng.randrange(256), rng.randrange(256), rng.randrange(256)) for _ in range(256)]
    raw = bytes(rng.randrange(256) for _ in range(4096))
    worker = _worker_with_palette(palette)
    native = worker._to_rgba32(raw, 64, 64, 8)
    reference = _numpy_reference(raw, 64, 64, 8, palette)
    assert native == reference


@NATIVE
def test_native_rgb32_passthrough():
    worker = _worker_with_palette([])
    raw = _random_bytes(64)
    # 32-битный BGRX уже совпадает с Format_RGB32; копия допустима,
    # важно побайтовое совпадение
    assert worker._to_rgba32(raw, 4, 4, 32) == raw


def test_numpy_fallback_still_works_without_native(monkeypatch):
    """Фолбэк: без vncpix конвертер считает через numpy."""
    worker = _worker_with_palette([])
    raw = _random_bytes(2)
    with monkeypatch.context() as mp:
        mp.setattr(vw, "_native_converter", None)
        out = worker._to_rgba32(raw, 1, 1, 16)
    assert out == _numpy_reference(raw, 1, 1, 16, [])
