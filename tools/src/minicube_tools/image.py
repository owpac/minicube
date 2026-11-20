"""Contents of an ESP32 application image (a `.bin` file for OTA).

esptool reads the image header and the segments. This module adds the
application description (`esp_app_desc_t`) and the memory region of
each segment.
"""

import struct
from dataclasses import dataclass
from pathlib import Path

from esptool.bin_image import LoadFirmwareImage

from minicube_tools.errors import MinicubeError
from minicube_tools.memory_map import MemoryRegion, find_region

__all__ = [
    "AppDescription",
    "FirmwareImage",
    "ImageFormatError",
    "Segment",
    "load_firmware_image",
    "parse_app_description",
]

ESP32_CHIP_NAME = "esp32"
APP_DESCRIPTION_MAGIC = 0xABCD5432
# esp_app_desc_t of ESP-IDF v4.4 (components/esp_app_format), 256 bytes.
APP_DESCRIPTION_FORMAT = "<II8x32s32s16s16s32s32s80x"
APP_DESCRIPTION_SIZE_BYTES = struct.calcsize(APP_DESCRIPTION_FORMAT)
# esptool adds padding segments with the load address 0, to align the
# flash segments on the 64 KB pages of the cache. The CPU never loads
# them.
PADDING_SEGMENT_ADDRESS = 0


class ImageFormatError(MinicubeError):
    """A file is not a correct ESP32 application image."""


@dataclass(frozen=True)
class AppDescription:
    """Application description (`esp_app_desc_t`) of an image.

    Attributes:
        secure_version: Version for the anti-rollback feature.
        version: Version of the application.
        project_name: Name of the project.
        compile_time: Time of the compilation.
        compile_date: Date of the compilation.
        idf_version: Version of ESP-IDF.
        elf_sha256: SHA-256 of the ELF file, in hexadecimal.
    """

    secure_version: int
    version: str
    project_name: str
    compile_time: str
    compile_date: str
    idf_version: str
    elf_sha256: str


@dataclass(frozen=True)
class Segment:
    """One segment of an image.

    Attributes:
        address: Load address of the segment.
        data: Bytes of the segment.
        file_offset: Offset of the segment data in the file.
        region: Memory region of the load address.
    """

    address: int
    data: bytes
    file_offset: int
    region: MemoryRegion

    @property
    def size_bytes(self) -> int:
        """Return the size of the segment."""
        return len(self.data)


@dataclass(frozen=True)
class FirmwareImage:
    """Contents of an ESP32 application image.

    Attributes:
        chip_id: Chip ID of the extended header (0 for the ESP32).
        entry_address: Address of the first instruction.
        segments: Segments, in the order of the file.
        app_description: Application description.
    """

    chip_id: int
    entry_address: int
    segments: tuple[Segment, ...]
    app_description: AppDescription


def _decode_text(raw_text: bytes) -> str:
    return raw_text.split(b"\0", 1)[0].decode("utf-8", errors="replace")


def parse_app_description(data: bytes) -> AppDescription:
    """Parse an application description.

    Args:
        data: Bytes that start with the application description. In an
            application image, the first segment starts with it.

    Returns:
        The application description.

    Raises:
        ImageFormatError: If the bytes do not start with the magic
            word of `esp_app_desc_t`.
    """
    if len(data) < APP_DESCRIPTION_SIZE_BYTES:
        raise ImageFormatError(
            f"The application description needs "
            f"{APP_DESCRIPTION_SIZE_BYTES} bytes, received {len(data)}."
        )
    fields = struct.unpack_from(APP_DESCRIPTION_FORMAT, data)
    (
        magic_word,
        secure_version,
        version,
        project_name,
        compile_time,
        compile_date,
        idf_version,
        elf_sha256,
    ) = fields
    if magic_word != APP_DESCRIPTION_MAGIC:
        raise ImageFormatError(
            f"No application description: magic word {magic_word:#010x}."
        )
    return AppDescription(
        secure_version=secure_version,
        version=_decode_text(version),
        project_name=_decode_text(project_name),
        compile_time=_decode_text(compile_time),
        compile_date=_decode_text(compile_date),
        idf_version=_decode_text(idf_version),
        elf_sha256=elf_sha256.hex(),
    )


def load_firmware_image(image_path: Path) -> FirmwareImage:
    """Load an ESP32 application image.

    Args:
        image_path: The `.bin` file of an application (not a full
            flash dump).

    Returns:
        The contents of the image.

    Raises:
        ImageFormatError: If the file is not an ESP32 application
            image.
    """
    image_bytes = image_path.read_bytes()
    try:
        esptool_image = LoadFirmwareImage(ESP32_CHIP_NAME, image_bytes)
    except Exception as error:
        # esptool raises FatalError and other exceptions for an
        # incorrect image. They have no common base class.
        raise ImageFormatError(
            f"{str(image_path)!r} is not an ESP32 image: {error}"
        ) from error
    segments = tuple(
        Segment(
            address=esptool_segment.addr,
            data=bytes(esptool_segment.data),
            file_offset=esptool_segment.file_offs,
            region=find_region(esptool_segment.addr),
        )
        for esptool_segment in esptool_image.segments
        if esptool_segment.addr != PADDING_SEGMENT_ADDRESS
    )
    if not segments:
        raise ImageFormatError(f"{str(image_path)!r} has no segment.")
    return FirmwareImage(
        chip_id=esptool_image.chip_id,
        entry_address=esptool_image.entrypoint,
        segments=segments,
        app_description=parse_app_description(segments[0].data),
    )
