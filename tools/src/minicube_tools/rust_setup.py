"""Installation of the Rust toolchain for the ESP32, in the repository.

rustup, cargo, the `esp` toolchain, ESP-IDF and their caches stay in
`.tools/`. Each command runs with `HOME` set to `.tools/home`. Thus a
tool that ignores the other variables writes nothing in the home
folder of the user.
"""

import os
import platform
import re
import shutil
import subprocess
import zipfile
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

from minicube_tools.errors import MinicubeError
from minicube_tools.project import ProjectPaths

__all__ = [
    "ESP_TOOLCHAIN_VERSION",
    "PlatformDownloads",
    "RustSetupError",
    "downloads_for_platform",
    "install_rust",
    "isolated_environment",
    "read_export_file",
    "run_rust_command",
    "rust_environment",
]

RUSTUP_INIT_NAME = "rustup-init"
LDPROXY_NAME = "ldproxy"

# Version of the Rust compiler for Xtensa (esp-rs/rust-build).
ESP_TOOLCHAIN_VERSION = "1.100.0.0"
ESP_TOOLCHAIN_NAME = "esp"
ESP_TARGET = "esp32"

INSTALL_TIMEOUT_SECONDS = 1800
EXECUTABLE_MODE = 0o755

# Variables of the caller that select another Rust or another ESP-IDF.
DROPPED_VARIABLE_PREFIXES = (
    "CARGO_",
    "ESP_IDF_",
    "IDF_",
    "PIP_",
    "RUSTC",
    "RUSTDOC",
    "RUSTFLAGS",
    "RUSTUP_",
    "VIRTUAL_ENV",
)
VIRTUAL_ENVIRONMENT_VARIABLE = "VIRTUAL_ENV"
EXPORT_LINE_PATTERN = re.compile(r'export (\w+)="(.*)"')
LIBCLANG_PATH_VARIABLE = "LIBCLANG_PATH"


class RustSetupError(MinicubeError):
    """The Rust toolchain cannot be installed or used."""


@dataclass(frozen=True)
class PlatformDownloads:
    """Downloaded Rust tools of one platform, from `downloads.toml`.

    Attributes:
        subfolder: Folder of the files in `.tools/downloads/`, or `None`
            for `.tools/downloads/` itself.
        rustup_group: Group of the rustup installer.
        espup_name: File name of espup.
        espup_group: Group of espup.
        ldproxy_archive_name: File name of the ZIP archive of ldproxy.
        ldproxy_group: Group of ldproxy.
    """

    subfolder: str | None
    rustup_group: str
    espup_name: str
    espup_group: str
    ldproxy_archive_name: str
    ldproxy_group: str

    def folder(self, paths: ProjectPaths) -> Path:
        """Return the folder of the downloaded files."""
        if self.subfolder is None:
            return paths.downloads
        return paths.downloads / self.subfolder


# The Mac of the developer, and the Linux runners of the CI.
PLATFORM_DOWNLOADS: dict[tuple[str, str], PlatformDownloads] = {
    ("Darwin", "arm64"): PlatformDownloads(
        subfolder=None,
        rustup_group="rustup",
        espup_name="espup-aarch64-apple-darwin",
        espup_group="espup",
        ldproxy_archive_name="ldproxy-aarch64-apple-darwin.zip",
        ldproxy_group="ldproxy",
    ),
    ("Linux", "x86_64"): PlatformDownloads(
        subfolder="linux-x86_64",
        rustup_group="rustup-linux",
        espup_name="espup-x86_64-unknown-linux-gnu",
        espup_group="espup-linux",
        ldproxy_archive_name="ldproxy-x86_64-unknown-linux-gnu.zip",
        ldproxy_group="ldproxy-linux",
    ),
}


def _rustup_home(paths: ProjectPaths) -> Path:
    return paths.tools / "rustup"


def _cargo_home(paths: ProjectPaths) -> Path:
    return paths.tools / "cargo"


def _cargo_bin(paths: ProjectPaths) -> Path:
    return _cargo_home(paths) / "bin"


def _export_file(paths: ProjectPaths) -> Path:
    return paths.tools / "rust/export-esp.sh"


def _version_file(paths: ProjectPaths) -> Path:
    return paths.tools / "rust/esp-toolchain-version"


def _path_without_virtual_environment(
    base_environment: Mapping[str, str],
) -> str:
    # `uv run` puts its virtual environment first in PATH. ESP-IDF
    # refuses to make its own Python environment from this Python.
    folders = base_environment.get("PATH", "").split(os.pathsep)
    virtual_environment = base_environment.get(VIRTUAL_ENVIRONMENT_VARIABLE)
    if virtual_environment:
        virtual_bin = str(Path(virtual_environment) / "bin")
        folders = [folder for folder in folders if folder != virtual_bin]
    return os.pathsep.join(folders)


def isolated_environment(
    paths: ProjectPaths,
    base_environment: Mapping[str, str],
) -> dict[str, str]:
    """Return an environment that keeps each Rust file in `.tools/`.

    Args:
        paths: Paths of the repository.
        base_environment: Environment of the caller.

    Returns:
        The environment for rustup, espup and cargo.
    """
    environment = {
        name: value
        for name, value in base_environment.items()
        if not name.startswith(DROPPED_VARIABLE_PREFIXES)
    }
    caller_path = _path_without_virtual_environment(base_environment)
    espressif_folder = paths.tools / "espressif"
    environment.update(
        {
            "HOME": str(paths.tools / "home"),
            "RUSTUP_HOME": str(_rustup_home(paths)),
            "CARGO_HOME": str(_cargo_home(paths)),
            "PATH": f"{_cargo_bin(paths)}{os.pathsep}{caller_path}",
            "PIP_CACHE_DIR": str(paths.tools / "pip-cache"),
            "IDF_TOOLS_PATH": str(espressif_folder),
            "ESP_IDF_TOOLS_INSTALL_DIR": f"custom:{espressif_folder}",
            "CARGO_TARGET_DIR": str(paths.firmware_output / "target"),
        }
    )
    return environment


def read_export_file(export_text: str) -> dict[str, str]:
    """Read the variables of the export file that espup writes.

    Args:
        export_text: Contents of the export file.

    Returns:
        The value of each `export NAME="value"` line, by name.
    """
    variables: dict[str, str] = {}
    for line in export_text.splitlines():
        match = EXPORT_LINE_PATTERN.fullmatch(line.strip())
        if match is not None:
            variables[match.group(1)] = match.group(2)
    return variables


def rust_environment(
    paths: ProjectPaths,
    base_environment: Mapping[str, str],
) -> dict[str, str]:
    """Return the environment to build the firmware.

    Args:
        paths: Paths of the repository.
        base_environment: Environment of the caller.

    Returns:
        The isolated environment, with the libclang of the `esp`
        toolchain for bindgen.

    Raises:
        RustSetupError: If the Rust toolchain is not installed.
    """
    export_file = _export_file(paths)
    if not _is_toolchain_installed(paths):
        raise RustSetupError(
            "The Rust toolchain is not installed. Run `minicube-tools "
            "rust install` first."
        )
    exported = read_export_file(export_file.read_text(encoding="utf-8"))
    libclang_path = exported.get(LIBCLANG_PATH_VARIABLE)
    if libclang_path is None:
        raise RustSetupError(
            f"{str(export_file)!r} has no {LIBCLANG_PATH_VARIABLE}."
        )
    environment = isolated_environment(paths, base_environment)
    environment[LIBCLANG_PATH_VARIABLE] = libclang_path
    return environment


def downloads_for_platform(system: str, machine: str) -> PlatformDownloads:
    """Return the downloaded Rust tools of a platform.

    Args:
        system: Name of the operating system, from `platform.system()`.
        machine: Name of the processor, from `platform.machine()`.

    Returns:
        The file names and the groups of `downloads.toml` for the
        platform.

    Raises:
        RustSetupError: If `downloads.toml` has no Rust tools for the
            platform.
    """
    platform_downloads = PLATFORM_DOWNLOADS.get((system, machine))
    if platform_downloads is None:
        supported_platforms = sorted(PLATFORM_DOWNLOADS)
        raise RustSetupError(
            "downloads.toml has the Rust tools for the platforms "
            f"{supported_platforms!r} only, not for {(system, machine)!r}."
        )
    return platform_downloads


def _downloaded_file(folder: Path, file_name: str, group: str) -> Path:
    file_path = folder / file_name
    if not file_path.is_file():
        raise RustSetupError(
            f"{str(file_path)!r} is missing. Run `minicube-tools "
            f"fetch {group}` first."
        )
    return file_path


def _install_executable(source_path: Path, target_path: Path) -> None:
    target_path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source_path, target_path)
    target_path.chmod(EXECUTABLE_MODE)


def _is_toolchain_installed(paths: ProjectPaths) -> bool:
    version_file = _version_file(paths)
    if not version_file.is_file() or not _export_file(paths).is_file():
        return False
    installed_version = version_file.read_text(encoding="utf-8").strip()
    return installed_version == ESP_TOOLCHAIN_VERSION


def _install_rustup(
    paths: ProjectPaths,
    downloads: PlatformDownloads,
    environment: dict[str, str],
) -> None:
    if (_cargo_bin(paths) / "rustup").is_file():
        return
    installer_path = paths.tools / "rust" / RUSTUP_INIT_NAME
    installer_download = _downloaded_file(
        downloads.folder(paths), RUSTUP_INIT_NAME, downloads.rustup_group
    )
    _install_executable(installer_download, installer_path)
    # espup installs the only toolchain. rustup must not change the
    # shell files of the user.
    subprocess.run(
        [
            str(installer_path),
            "-y",
            "--no-modify-path",
            "--default-toolchain",
            "none",
            "--profile",
            "minimal",
        ],
        env=environment,
        check=True,
        timeout=INSTALL_TIMEOUT_SECONDS,
    )


def _install_esp_toolchain(
    paths: ProjectPaths,
    downloads: PlatformDownloads,
    environment: dict[str, str],
) -> None:
    if _is_toolchain_installed(paths):
        return
    espup_path = _cargo_bin(paths) / "espup"
    espup_download = _downloaded_file(
        downloads.folder(paths), downloads.espup_name, downloads.espup_group
    )
    _install_executable(espup_download, espup_path)
    # `--std` skips GCC: esp-idf-sys installs the GCC of ESP-IDF.
    subprocess.run(
        [
            str(espup_path),
            "install",
            "--targets",
            ESP_TARGET,
            "--std",
            "--name",
            ESP_TOOLCHAIN_NAME,
            "--toolchain-version",
            ESP_TOOLCHAIN_VERSION,
            "--export-file",
            str(_export_file(paths)),
        ],
        env=environment,
        check=True,
        timeout=INSTALL_TIMEOUT_SECONDS,
    )
    _version_file(paths).write_text(
        f"{ESP_TOOLCHAIN_VERSION}\n", encoding="utf-8"
    )


def _install_ldproxy(
    paths: ProjectPaths, downloads: PlatformDownloads
) -> None:
    ldproxy_path = _cargo_bin(paths) / LDPROXY_NAME
    if ldproxy_path.is_file():
        return
    archive_path = _downloaded_file(
        downloads.folder(paths),
        downloads.ldproxy_archive_name,
        downloads.ldproxy_group,
    )
    with zipfile.ZipFile(archive_path) as archive:
        archive.extract(LDPROXY_NAME, path=ldproxy_path.parent)
    ldproxy_path.chmod(EXECUTABLE_MODE)


def install_rust(
    paths: ProjectPaths,
    base_environment: Mapping[str, str],
) -> Path:
    """Install rustup, the `esp` toolchain and ldproxy in `.tools/`.

    The downloaded files of the platform must be in
    `.tools/downloads/`: run `minicube-tools fetch rustup espup
    ldproxy` first (on Linux: `rustup-linux espup-linux
    ldproxy-linux`). The function does not install again a part
    that is already installed.

    Args:
        paths: Paths of the repository.
        base_environment: Environment of the caller.

    Returns:
        The folder of the installed commands.

    Raises:
        RustSetupError: If the platform is not supported, or if a
            downloaded file is missing.
    """
    downloads = downloads_for_platform(platform.system(), platform.machine())
    environment = isolated_environment(paths, base_environment)
    Path(environment["HOME"]).mkdir(parents=True, exist_ok=True)
    _export_file(paths).parent.mkdir(parents=True, exist_ok=True)
    _install_rustup(paths, downloads, environment)
    _install_esp_toolchain(paths, downloads, environment)
    _install_ldproxy(paths, downloads)
    return _cargo_bin(paths)


def run_rust_command(
    paths: ProjectPaths,
    command: Sequence[str],
    environment: Mapping[str, str],
    *,
    timeout_seconds: int,
) -> int:
    """Run a command in the Rust workspace of the firmware.

    Args:
        paths: Paths of the repository.
        command: Program and arguments, for example `cargo clippy`.
        environment: Environment from `rust_environment`.
        timeout_seconds: Time limit of the command.

    Returns:
        The exit code of the command.

    Raises:
        RustSetupError: If the program does not exist.
    """
    try:
        completed = subprocess.run(
            list(command),
            cwd=paths.firmware,
            env=dict(environment),
            check=False,
            timeout=timeout_seconds,
        )
    except FileNotFoundError as error:
        raise RustSetupError(
            f"Unknown program {command[0]!r} in the Rust environment."
        ) from error
    return completed.returncode
