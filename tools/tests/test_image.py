from pathlib import Path

import pytest

from minicube_tools.image import (
    ImageFormatError,
    load_firmware_image,
    parse_app_description,
)


def test_parse_app_description_reads_the_text_fields(
    app_description_bytes: bytes,
) -> None:
    description = parse_app_description(app_description_bytes)

    assert description.secure_version == 3
    assert description.version == "V9.9.9"
    assert description.project_name == "demo-project"
    assert description.compile_time == "12:34:56"
    assert description.compile_date == "Jan  2 2026"
    assert description.idf_version == "v4.4.7"
    assert description.elf_sha256.startswith("000102030405")


def test_parse_app_description_refuses_an_incorrect_magic_word(
    app_description_bytes: bytes,
) -> None:
    incorrect_bytes = bytes(4) + app_description_bytes[4:]

    with pytest.raises(ImageFormatError, match="magic word"):
        parse_app_description(incorrect_bytes)


def test_parse_app_description_refuses_short_data() -> None:
    with pytest.raises(ImageFormatError, match="256 bytes"):
        parse_app_description(bytes(10))


def test_load_firmware_image_reads_entry_and_segments(
    firmware_image_path: Path,
) -> None:
    firmware_image = load_firmware_image(firmware_image_path)

    assert firmware_image.chip_id == 0
    assert firmware_image.entry_address == 0x4008_0004
    assert [segment.address for segment in firmware_image.segments] == [
        0x3FFB_0000,
        0x4008_0000,
    ]
    assert [segment.region.name for segment in firmware_image.segments] == [
        "dram",
        "iram",
    ]
    assert firmware_image.app_description.project_name == "demo-project"


def test_load_firmware_image_refuses_another_file(tmp_path: Path) -> None:
    text_path = tmp_path / "notes.txt"
    text_path.write_text("not an image", encoding="utf-8")

    with pytest.raises(ImageFormatError, match="not an ESP32 image"):
        load_firmware_image(text_path)


def test_load_firmware_image_ignores_padding_segments(
    padded_image_path: Path,
) -> None:
    firmware_image = load_firmware_image(padded_image_path)

    assert [segment.address for segment in firmware_image.segments] == [
        0x3FFB_0000
    ]
