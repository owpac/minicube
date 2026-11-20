"""Build of the rescue firmware and of its OTA image.

The build puts the Wi-Fi name and the Wi-Fi password of the device in
the firmware. Thus each output file goes to `work/firmware/`, which
git ignores. The module does not show these 2 values.
"""

import json
import subprocess
import sys
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path

from minicube_tools.download import sha256_of_file
from minicube_tools.errors import MinicubeError
from minicube_tools.project import ProjectPaths
from minicube_tools.rust_setup import run_rust_command

__all__ = [
    "RescueBuildError",
    "RescueImage",
    "WifiCredentials",
    "build_rescue_image",
    "load_wifi_credentials",
]

SSID_KEY = "a"
PASSWORD_KEY = "p"  # noqa: S105 (name of a JSON key, not a password)
SSID_VARIABLE = "MINICUBE_WIFI_SSID"
PASSWORD_VARIABLE = "MINICUBE_WIFI_PASSWORD"  # noqa: S105 (variable name)
# IEEE 802.11 limits. ESP-IDF stores the values in arrays of this size.
MAX_SSID_BYTES = 32
MAX_PASSWORD_BYTES = 64

PACKAGE_NAME = "minicube-rescue"
ELF_PATH_IN_TARGET = Path("xtensa-esp32-espidf/release") / PACKAGE_NAME
IMAGE_NAME = f"{PACKAGE_NAME}.bin"
# The official application has 2 149 008 bytes, so each OTA partition
# has this size or more. The limit keeps a margin.
MAX_IMAGE_SIZE_BYTES = 2_000_000
BUILD_TIMEOUT_SECONDS = 3600
IMAGE_TIMEOUT_SECONDS = 120


class RescueBuildError(MinicubeError):
    """The rescue firmware cannot be built."""


@dataclass(frozen=True)
class WifiCredentials:
    """Wi-Fi network of the device.

    The text form of the object does not show the 2 values.

    Attributes:
        ssid: Name of the Wi-Fi network.
        password: Password of the Wi-Fi network.
    """

    ssid: str = field(repr=False)
    password: str = field(repr=False)


@dataclass(frozen=True)
class RescueImage:
    """OTA image of the rescue firmware.

    Attributes:
        path: Image file.
        size_bytes: Size of the image file.
        sha256: SHA-256 of the image file, in lowercase hexadecimal.
    """

    path: Path
    size_bytes: int
    sha256: str


def _required_text(
    configuration: Mapping[str, object],
    key: str,
    max_size_bytes: int,
    configuration_path: Path,
) -> str:
    # The messages do not show the value: it is a secret.
    value = configuration.get(key)
    if not isinstance(value, str) or not value:
        raise RescueBuildError(
            f"{str(configuration_path)!r}: the key {key!r} must be a "
            "text value that is not empty."
        )
    if len(value.encode("utf-8")) > max_size_bytes:
        raise RescueBuildError(
            f"{str(configuration_path)!r}: the value of the key "
            f"{key!r} has more than {max_size_bytes} bytes."
        )
    return value


def load_wifi_credentials(configuration_path: Path) -> WifiCredentials:
    """Load the Wi-Fi network from the configuration of the device.

    Args:
        configuration_path: Copy of `/.sys/config.json` of the device.
            The key `a` is the network name, the key `p` the password.

    Returns:
        The Wi-Fi network.

    Raises:
        RescueBuildError: If the file is missing or not correct.
    """
    try:
        configuration_text = configuration_path.read_text(encoding="utf-8")
    except FileNotFoundError as error:
        raise RescueBuildError(
            f"{str(configuration_path)!r} is missing. Copy "
            "`/.sys/config.json` from the device first."
        ) from error
    try:
        configuration = json.loads(configuration_text)
    except json.JSONDecodeError:
        # No exception chain: the cause can show a part of the file.
        raise RescueBuildError(
            f"{str(configuration_path)!r} is not correct JSON."
        ) from None
    if not isinstance(configuration, dict):
        raise RescueBuildError(
            f"{str(configuration_path)!r} must contain a JSON object."
        )
    return WifiCredentials(
        ssid=_required_text(
            configuration, SSID_KEY, MAX_SSID_BYTES, configuration_path
        ),
        password=_required_text(
            configuration,
            PASSWORD_KEY,
            MAX_PASSWORD_BYTES,
            configuration_path,
        ),
    )


def _convert_elf_to_image(elf_path: Path, image_path: Path) -> None:
    # The flash settings are the values of the official image header.
    subprocess.run(
        [
            sys.executable,
            "-m",
            "esptool",
            "--chip",
            "esp32",
            "elf2image",
            "--flash-mode",
            "dio",
            "--flash-freq",
            "80m",
            "--flash-size",
            "8MB",
            "--output",
            str(image_path),
            str(elf_path),
        ],
        check=True,
        timeout=IMAGE_TIMEOUT_SECONDS,
    )


def build_rescue_image(
    paths: ProjectPaths,
    credentials: WifiCredentials,
    environment: Mapping[str, str],
) -> RescueImage:
    """Build the rescue firmware, then make its OTA image.

    Args:
        paths: Paths of the repository.
        credentials: Wi-Fi network that the firmware joins.
        environment: Environment from `rust_environment`.

    Returns:
        The OTA image, in `work/firmware/`.

    Raises:
        RescueBuildError: If the build does not complete, or if the
            image is too large for an OTA partition.
    """
    build_environment = {
        **environment,
        SSID_VARIABLE: credentials.ssid,
        PASSWORD_VARIABLE: credentials.password,
    }
    exit_code = run_rust_command(
        paths,
        ["cargo", "build", "--release", "--package", PACKAGE_NAME],
        build_environment,
        timeout_seconds=BUILD_TIMEOUT_SECONDS,
    )
    if exit_code != 0:
        raise RescueBuildError(
            f"cargo stopped with the exit code {exit_code}."
        )
    elf_path = Path(environment["CARGO_TARGET_DIR"]) / ELF_PATH_IN_TARGET
    image_path = paths.firmware_output / IMAGE_NAME
    _convert_elf_to_image(elf_path, image_path)
    size_bytes = image_path.stat().st_size
    if size_bytes >= MAX_IMAGE_SIZE_BYTES:
        raise RescueBuildError(
            f"{str(image_path)!r} has {size_bytes} bytes. The limit is "
            f"{MAX_IMAGE_SIZE_BYTES} bytes."
        )
    return RescueImage(
        path=image_path,
        size_bytes=size_bytes,
        sha256=sha256_of_file(image_path),
    )
