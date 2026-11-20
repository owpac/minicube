"""Memory map of the ESP32 (classic, Xtensa LX6).

Source: ESP32 Technical Reference Manual, chapter "System and Memory",
table "Address Mapping".
"""

from dataclasses import dataclass

from minicube_tools.errors import MinicubeError

__all__ = [
    "ESP32_REGIONS",
    "MemoryRegion",
    "UnknownRegionError",
    "find_region",
]


class UnknownRegionError(MinicubeError):
    """An address is in no known memory region."""


@dataclass(frozen=True)
class MemoryRegion:
    """One region of the ESP32 address space.

    Attributes:
        name: Short name of the region.
        start_address: First address of the region.
        end_address: First address after the region.
        is_executable: True if the CPU runs code from the region.
        is_writable: True if the program can write to the region.
        description: Text for the user.
    """

    name: str
    start_address: int
    end_address: int
    is_executable: bool
    is_writable: bool
    description: str

    def contains(self, address: int) -> bool:
        """Return True if the address is in the region."""
        return self.start_address <= address < self.end_address


ESP32_REGIONS = (
    MemoryRegion(
        name="drom",
        start_address=0x3F40_0000,
        end_address=0x3F80_0000,
        is_executable=False,
        is_writable=False,
        description="flash data, read through the cache",
    ),
    MemoryRegion(
        name="extram",
        start_address=0x3F80_0000,
        end_address=0x3FC0_0000,
        is_executable=False,
        is_writable=True,
        description="external PSRAM",
    ),
    MemoryRegion(
        name="peripherals",
        start_address=0x3FF0_0000,
        end_address=0x3FF8_0000,
        is_executable=False,
        is_writable=True,
        description="registers of the peripherals",
    ),
    MemoryRegion(
        name="rtc_dram",
        start_address=0x3FF8_0000,
        end_address=0x3FF8_2000,
        is_executable=False,
        is_writable=True,
        description="RTC fast memory, data bus",
    ),
    MemoryRegion(
        name="rom_data",
        start_address=0x3FF9_0000,
        end_address=0x3FFA_0000,
        is_executable=False,
        is_writable=False,
        description="internal ROM 1, data bus",
    ),
    MemoryRegion(
        name="dram",
        start_address=0x3FFA_E000,
        end_address=0x4000_0000,
        is_executable=False,
        is_writable=True,
        description="internal SRAM, data bus",
    ),
    MemoryRegion(
        name="rom",
        start_address=0x4000_0000,
        end_address=0x4007_0000,
        is_executable=True,
        is_writable=False,
        description="internal ROM 0, instruction bus",
    ),
    MemoryRegion(
        name="iram",
        start_address=0x4007_0000,
        end_address=0x400C_0000,
        is_executable=True,
        is_writable=True,
        description="internal SRAM, instruction bus",
    ),
    MemoryRegion(
        name="rtc_iram",
        start_address=0x400C_0000,
        end_address=0x400C_2000,
        is_executable=True,
        is_writable=True,
        description="RTC fast memory, instruction bus",
    ),
    MemoryRegion(
        name="irom",
        start_address=0x400C_2000,
        end_address=0x40C0_0000,
        is_executable=True,
        is_writable=False,
        description="flash code, read through the cache",
    ),
    MemoryRegion(
        name="rtc_slow",
        start_address=0x5000_0000,
        end_address=0x5000_2000,
        is_executable=False,
        is_writable=True,
        description="RTC slow memory",
    ),
)


def find_region(address: int) -> MemoryRegion:
    """Return the memory region of an address.

    Raises:
        UnknownRegionError: If the address is in no known region.
    """
    for region in ESP32_REGIONS:
        if region.contains(address):
            return region
    raise UnknownRegionError(
        f"The address {address:#010x} is in no known ESP32 region."
    )
