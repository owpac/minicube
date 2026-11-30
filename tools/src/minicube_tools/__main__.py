"""Command line of minicube-tools.

Run the commands from the repository, with mise:

    mise exec -- uv run --project tools minicube-tools <command>
"""

import argparse
import os
import sys
from collections.abc import Callable, Sequence
from pathlib import Path

from minicube_tools.download import download_file
from minicube_tools.errors import MinicubeError
from minicube_tools.firmware_build import (
    FIRMWARE_PACKAGES,
    WIFI_PACKAGES,
    build_firmware_image,
    load_wifi_credentials,
)
from minicube_tools.image import FirmwareImage, load_firmware_image
from minicube_tools.manifest import load_manifest
from minicube_tools.project import ProjectPaths, find_project_paths
from minicube_tools.rust_setup import (
    install_rust,
    run_rust_command,
    rust_environment,
)

RUST_COMMAND_TIMEOUT_SECONDS = 3600


def _print_image(image_path: Path, firmware_image: FirmwareImage) -> None:
    description = firmware_image.app_description
    print(f"File:          {image_path}")
    print(f"Chip ID:       {firmware_image.chip_id}")
    print(f"Entry address: {firmware_image.entry_address:#010x}")
    print(f"Project name:  {description.project_name}")
    print(f"Version:       {description.version}")
    print(f"ESP-IDF:       {description.idf_version}")
    print(
        f"Compiled:      {description.compile_date} {description.compile_time}"
    )
    print(f"ELF SHA-256:   {description.elf_sha256}")
    print("Segments:")
    for segment in firmware_image.segments:
        print(
            f"  {segment.address:#010x}  {segment.size_bytes:>8} bytes  "
            f"{segment.region.name:<9} {segment.region.description}"
        )


def _run_fetch(paths: ProjectPaths, group_names: Sequence[str]) -> int:
    groups = load_manifest(paths.manifest)
    selected_names = list(group_names) if group_names else list(groups)
    unknown_names = [name for name in selected_names if name not in groups]
    if unknown_names:
        raise MinicubeError(f"Unknown download groups: {unknown_names!r}")
    for group_name in selected_names:
        group = groups[group_name]
        print(f"{group.name}: {group.description}")
        for download in group.files:
            target_path = paths.root / group.destination / download.file_name
            is_downloaded = download_file(
                group.url_of(download), target_path, download.sha256
            )
            status = "downloaded" if is_downloaded else "already present"
            print(f"  {status}: {target_path.relative_to(paths.root)}")
    return 0


def _run_info(image_path: Path) -> int:
    _print_image(image_path, load_firmware_image(image_path))
    return 0


def _run_rust_install(paths: ProjectPaths) -> int:
    commands_folder = install_rust(paths, os.environ)
    print(f"Rust commands: {commands_folder.relative_to(paths.root)}")
    return 0


def _run_rust_run(paths: ProjectPaths, command: Sequence[str]) -> int:
    return run_rust_command(
        paths,
        command,
        rust_environment(paths, os.environ),
        timeout_seconds=RUST_COMMAND_TIMEOUT_SECONDS,
    )


def _run_firmware_build(paths: ProjectPaths, package: str) -> int:
    credentials = None
    if package in WIFI_PACKAGES:
        credentials = load_wifi_credentials(paths.device_configuration)
    firmware_image = build_firmware_image(
        paths, package, credentials, rust_environment(paths, os.environ)
    )
    print(f"Image:   {firmware_image.path.relative_to(paths.root)}")
    print(f"Size:    {firmware_image.size_bytes} bytes")
    print(f"SHA-256: {firmware_image.sha256}")
    return 0


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="minicube-tools",
        description="Tools of the minicube firmware.",
    )
    commands = parser.add_subparsers(dest="command", required=True)

    fetch = commands.add_parser(
        "fetch", help="Download the files of downloads.toml."
    )
    fetch.add_argument(
        "groups", nargs="*", help="Groups to download (default: all)."
    )

    info = commands.add_parser(
        "info", help="Show the contents of an ESP32 application image."
    )
    info.add_argument("image", type=Path)

    rust = commands.add_parser("rust", help="Use the Rust toolchain.")
    rust_commands = rust.add_subparsers(dest="rust_command", required=True)
    rust_commands.add_parser(
        "install", help="Install rustup and the esp toolchain in .tools/."
    )
    rust_run = rust_commands.add_parser(
        "run", help="Run a command in firmware/, with the Rust environment."
    )
    rust_run.add_argument(
        "rust_arguments",
        nargs="+",
        metavar="argument",
        help="Program and arguments, after `--`.",
    )

    firmware = commands.add_parser("firmware", help="Use the firmware.")
    firmware_commands = firmware.add_subparsers(
        dest="firmware_command", required=True
    )
    firmware_build = firmware_commands.add_parser(
        "build", help="Build an OTA image into work/firmware/."
    )
    firmware_build.add_argument(
        "package", choices=FIRMWARE_PACKAGES, help="Firmware package."
    )
    return parser


type CommandRunner = Callable[[ProjectPaths, argparse.Namespace], int]

RUST_COMMANDS: dict[str, CommandRunner] = {
    "install": lambda paths, arguments: _run_rust_install(paths),
    "run": lambda paths, arguments: _run_rust_run(
        paths, arguments.rust_arguments
    ),
}

FIRMWARE_COMMANDS: dict[str, CommandRunner] = {
    "build": lambda paths, arguments: _run_firmware_build(
        paths, arguments.package
    ),
}

COMMANDS: dict[str, CommandRunner] = {
    "fetch": lambda paths, arguments: _run_fetch(paths, arguments.groups),
    "info": lambda paths, arguments: _run_info(arguments.image),
    "rust": lambda paths, arguments: RUST_COMMANDS[arguments.rust_command](
        paths, arguments
    ),
    "firmware": lambda paths, arguments: FIRMWARE_COMMANDS[
        arguments.firmware_command
    ](paths, arguments),
}


def main(argv: Sequence[str] | None = None) -> int:
    """Run the command line and return the exit code."""
    arguments = _build_parser().parse_args(argv)
    try:
        paths = find_project_paths(Path.cwd(), os.environ)
        return COMMANDS[arguments.command](paths, arguments)
    except MinicubeError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
