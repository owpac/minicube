import struct
from pathlib import Path

import pytest
from esptool.bin_image import ELFSection, ESP32FirmwareImage

APP_DESCRIPTION_MAGIC = 0xABCD5432


def _text_field(text: str, size_bytes: int) -> bytes:
    return text.encode("utf-8").ljust(size_bytes, b"\0")


@pytest.fixture
def app_description_bytes() -> bytes:
    return b"".join(
        (
            struct.pack("<II", APP_DESCRIPTION_MAGIC, 3),
            bytes(8),
            _text_field("V9.9.9", 32),
            _text_field("demo-project", 32),
            _text_field("12:34:56", 16),
            _text_field("Jan  2 2026", 16),
            _text_field("v4.4.7", 32),
            bytes(range(32)),
            bytes(80),
        )
    )


@pytest.fixture
def firmware_image_path(tmp_path: Path, app_description_bytes: bytes) -> Path:
    esptool_image = ESP32FirmwareImage()
    esptool_image.entrypoint = 0x4008_0004
    esptool_image.segments = [
        ELFSection(b".dram0.data", 0x3FFB_0000, app_description_bytes, 0),
        ELFSection(b".iram0.text", 0x4008_0000, bytes(16), 0),
    ]
    image_path = tmp_path / "demo.bin"
    esptool_image.save(str(image_path))
    return image_path


@pytest.fixture
def padded_image_path(tmp_path: Path, app_description_bytes: bytes) -> Path:
    esptool_image = ESP32FirmwareImage()
    esptool_image.entrypoint = 0x4008_0004
    esptool_image.segments = [
        ELFSection(b".dram0.data", 0x3FFB_0000, app_description_bytes, 0),
        ELFSection(b".padding", 0x0000_0000, bytes(16), 0),
    ]
    image_path = tmp_path / "padded.bin"
    esptool_image.save(str(image_path))
    return image_path
