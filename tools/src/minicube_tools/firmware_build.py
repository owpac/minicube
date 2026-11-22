"""Build of a firmware package and of its OTA image.

The image of `minicube` is general: it has no Wi-Fi network and no
server. The device keeps these settings in its NVS.

The build puts the Wi-Fi name and the Wi-Fi password of the device in
the development firmwares `minicube-bench` and `minicube-rescue`: they
have no settings in the NVS. Thus each output file goes to
`work/firmware/`, which git ignores. The module does not show these 2
values.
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
    "FIRMWARE_PACKAGES",
    "WIFI_PACKAGES",
    "BuiltImage",
    "FirmwareBuildError",
    "WifiCredentials",
    "build_firmware_image",
    "load_wifi_credentials",
    "package_environment",
    "wifi_environment",
]

SSID_KEY = "a"
PASSWORD_KEY = "p"  # noqa: S105 (name of a JSON key, not a password)
SSID_VARIABLE = "MINICUBE_WIFI_SSID"
PASSWORD_VARIABLE = "MINICUBE_WIFI_PASSWORD"  # noqa: S105 (variable name)
# IEEE 802.11 limits. ESP-IDF stores the values in arrays of this size.
MAX_SSID_BYTES = 32
MAX_PASSWORD_BYTES = 64

# Binary packages of the cargo workspace in firmware/.
FIRMWARE_PACKAGES = ("minicube", "minicube-bench", "minicube-rescue")
# Packages that get the Wi-Fi network of the device at build time. These
# development firmwares stay on the computer: never publish them.
WIFI_PACKAGES = ("minicube-bench", "minicube-rescue")
ROOT_CRATE_VARIABLE = "ESP_IDF_SYS_ROOT_CRATE"
WORKSPACE_FOLDER_VARIABLE = "CARGO_WORKSPACE_DIR"
TARGET_FOLDER_VARIABLE = "CARGO_TARGET_DIR"
SDKCONFIG_DEFAULTS_VARIABLE = "ESP_IDF_SDKCONFIG_DEFAULTS"
# ESP-IDF settings of all the packages, relative to firmware/.
SHARED_SDKCONFIG_DEFAULTS = Path("sdkconfig.defaults")
# ESP-IDF settings that only one package adds, relative to firmware/.
# ESP-IDF builds one time for each set of settings. Thus each of these
# packages has its own target folder.
PACKAGE_SDKCONFIG_DEFAULTS = {
    "minicube": Path("minicube/sdkconfig.defaults"),
    "minicube-bench": Path("bench/sdkconfig.defaults"),
}
ELF_FOLDER_IN_TARGET = Path("xtensa-esp32-espidf/release")
# The official application has 2 149 008 bytes, so each OTA partition
# has this size or more. The limit keeps a margin.
MAX_IMAGE_SIZE_BYTES = 2_000_000
BUILD_TIMEOUT_SECONDS = 3600
IMAGE_TIMEOUT_SECONDS = 120


class FirmwareBuildError(MinicubeError):
    """A firmware package cannot be built."""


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
class BuiltImage:
    """OTA image of a firmware package.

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
        raise FirmwareBuildError(
            f"{str(configuration_path)!r}: the key {key!r} must be a "
            "text value that is not empty."
        )
    if len(value.encode("utf-8")) > max_size_bytes:
        raise FirmwareBuildError(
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
        FirmwareBuildError: If the file is missing or not correct.
    """
    try:
        configuration_text = configuration_path.read_text(encoding="utf-8")
    except FileNotFoundError as error:
        raise FirmwareBuildError(
            f"{str(configuration_path)!r} is missing. Copy "
            "`/.sys/config.json` from the device first."
        ) from error
    try:
        configuration = json.loads(configuration_text)
    except json.JSONDecodeError:
        # No exception chain: the cause can show a part of the file.
        raise FirmwareBuildError(
            f"{str(configuration_path)!r} is not correct JSON."
        ) from None
    if not isinstance(configuration, dict):
        raise FirmwareBuildError(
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


def package_environment(
    paths: ProjectPaths,
    package: str,
    environment: Mapping[str, str],
) -> dict[str, str]:
    """Return the build environment of a firmware package.

    A package of `PACKAGE_SDKCONFIG_DEFAULTS` gets the shared ESP-IDF
    settings, then its own settings, and the target folder
    `work/firmware/target-<package>`. It is also the root crate of
    esp-idf-sys: the workspace is virtual, and esp-idf-sys reads the
    extra ESP-IDF components of the root crate only. esp-idf-sys looks
    for the workspace in the parent of the target folder, thus the
    function also gives the folder `firmware/`. The other packages
    keep the environment and the settings of
    `firmware/.cargo/config.toml`.

    esp-idf-sys ignores a missing settings file without a message.
    Thus the function makes sure that each file exists.

    Args:
        paths: Paths of the repository.
        package: Name of a binary package of the cargo workspace.
        environment: Environment from `rust_environment`.

    Returns:
        A copy of the environment, with the changes for the package.

    Raises:
        FirmwareBuildError: If a settings file of the package is
            missing.
    """
    package_settings = PACKAGE_SDKCONFIG_DEFAULTS.get(package)
    if package_settings is None:
        return dict(environment)
    settings_paths = [
        paths.firmware / SHARED_SDKCONFIG_DEFAULTS,
        paths.firmware / package_settings,
    ]
    for settings_path in settings_paths:
        if not settings_path.is_file():
            raise FirmwareBuildError(
                f"{str(settings_path)!r} is missing. The package "
                f"{package!r} needs it."
            )
    # esp-idf-sys reads a list of files separated by ";". A relative
    # path is relative to the parent of the target folder, thus the
    # paths are absolute.
    settings_list = ";".join(str(path) for path in settings_paths)
    target_folder = paths.firmware_output / f"target-{package}"
    return {
        **environment,
        SDKCONFIG_DEFAULTS_VARIABLE: settings_list,
        TARGET_FOLDER_VARIABLE: str(target_folder),
        ROOT_CRATE_VARIABLE: package,
        WORKSPACE_FOLDER_VARIABLE: str(paths.firmware),
    }


def wifi_environment(
    package: str,
    credentials: WifiCredentials | None,
    environment: Mapping[str, str],
) -> dict[str, str]:
    """Return the build environment with the Wi-Fi values of a package.

    Only the packages of `WIFI_PACKAGES` get the 2 values. For the other
    packages, the function also removes the values that the shell
    gives: their image never contains the Wi-Fi network.

    Args:
        package: Name of a binary package of the cargo workspace.
        credentials: Wi-Fi network of the device, or `None`.
        environment: Environment from `package_environment`.

    Returns:
        A copy of the environment, with or without the 2 values.

    Raises:
        FirmwareBuildError: If a package of `WIFI_PACKAGES` has no
            Wi-Fi network.
    """
    environment_without_wifi = {
        name: value
        for name, value in environment.items()
        if name not in {SSID_VARIABLE, PASSWORD_VARIABLE}
    }
    if package not in WIFI_PACKAGES:
        return environment_without_wifi
    if credentials is None:
        raise FirmwareBuildError(
            f"The package {package!r} needs the Wi-Fi network of the device."
        )
    return {
        **environment_without_wifi,
        SSID_VARIABLE: credentials.ssid,
        PASSWORD_VARIABLE: credentials.password,
    }


def build_firmware_image(
    paths: ProjectPaths,
    package: str,
    credentials: WifiCredentials | None,
    environment: Mapping[str, str],
) -> BuiltImage:
    """Build a firmware package, then make its OTA image.

    Args:
        paths: Paths of the repository.
        package: Name of a binary package of the cargo workspace.
        credentials: Wi-Fi network that the firmware joins. Only the
            packages of `WIFI_PACKAGES` use it, and they need it. The
            image of the other packages never contains it.
        environment: Environment from `rust_environment`.

    Returns:
        The OTA image `work/firmware/<package>.bin`.

    Raises:
        FirmwareBuildError: If the package is unknown, if a package
            of `WIFI_PACKAGES` has no Wi-Fi network, if the build does
            not complete, or if the image is too large for an OTA
            partition.
    """
    if package not in FIRMWARE_PACKAGES:
        raise FirmwareBuildError(
            f"Unknown firmware package {package!r}. The packages are "
            f"{FIRMWARE_PACKAGES!r}."
        )
    build_environment = wifi_environment(
        package,
        credentials,
        package_environment(paths, package, environment),
    )
    exit_code = run_rust_command(
        paths,
        ["cargo", "build", "--release", "--package", package],
        build_environment,
        timeout_seconds=BUILD_TIMEOUT_SECONDS,
    )
    if exit_code != 0:
        raise FirmwareBuildError(
            f"cargo stopped with the exit code {exit_code}."
        )
    target_folder = Path(build_environment[TARGET_FOLDER_VARIABLE])
    elf_path = target_folder / ELF_FOLDER_IN_TARGET / package
    image_path = paths.firmware_output / f"{package}.bin"
    _convert_elf_to_image(elf_path, image_path)
    size_bytes = image_path.stat().st_size
    if size_bytes >= MAX_IMAGE_SIZE_BYTES:
        raise FirmwareBuildError(
            f"{str(image_path)!r} has {size_bytes} bytes. The limit is "
            f"{MAX_IMAGE_SIZE_BYTES} bytes."
        )
    return BuiltImage(
        path=image_path,
        size_bytes=size_bytes,
        sha256=sha256_of_file(image_path),
    )
