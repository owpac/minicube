"""Command line of minicube-tools.

Run the commands from the repository, with mise:

    mise exec -- uv run --project tools minicube-tools <command>
"""

import argparse
import os
import re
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
from minicube_tools.function_diff import (
    FunctionFingerprint,
    compare_functions,
)
from minicube_tools.image import FirmwareImage, load_firmware_image
from minicube_tools.linker_symbols import parse_linker_symbols
from minicube_tools.manifest import load_manifest
from minicube_tools.project import ProjectPaths, find_project_paths
from minicube_tools.rust_setup import (
    install_rust,
    run_rust_command,
    rust_environment,
)

PERIPHERALS_LINKER_SCRIPT = "esp32.peripherals.ld"
PROGRESS_STEP = 500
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


def _run_ghidra_install(paths: ProjectPaths) -> int:
    from minicube_tools.ghidra_setup import (  # noqa: PLC0415
        extract_rom_elf,
        install_ghidra,
    )

    install_folder = install_ghidra(paths)
    rom_elf_path = extract_rom_elf(paths)
    print(f"Ghidra:  {install_folder.relative_to(paths.root)}")
    print(f"ROM ELF: {rom_elf_path.relative_to(paths.root)}")
    return 0


def _run_ghidra_import(
    paths: ProjectPaths,
    image_path: Path,
    program_name: str | None,
) -> int:
    from minicube_tools.ghidra_import import import_firmware  # noqa: PLC0415
    from minicube_tools.ghidra_setup import (  # noqa: PLC0415
        extract_rom_elf,
        start_ghidra,
    )

    firmware_image = load_firmware_image(image_path)
    peripherals_script = paths.downloads / PERIPHERALS_LINKER_SCRIPT
    if not peripherals_script.is_file():
        raise MinicubeError(
            f"{str(peripherals_script)!r} is missing. Run "
            "`minicube-tools fetch soc` first."
        )
    peripheral_symbols = parse_linker_symbols(
        peripherals_script.read_text(encoding="utf-8")
    )
    start_ghidra(paths)
    report = import_firmware(
        project_folder=paths.ghidra_projects,
        program_name=program_name or image_path.stem,
        firmware_image=firmware_image,
        rom_elf_path=extract_rom_elf(paths),
        peripheral_symbols=peripheral_symbols,
    )
    print(f"Program:   {report.program_name}")
    print(f"Blocks:    {', '.join(report.block_names)}")
    print(f"Functions: {report.function_count}")
    print(f"Strings:   {report.defined_string_count}")
    return 0


def _run_ghidra_strings(
    paths: ProjectPaths,
    program_name: str,
    pattern: str,
) -> int:
    from minicube_tools.ghidra_query import (  # noqa: PLC0415
        find_strings,
        open_program,
    )
    from minicube_tools.ghidra_setup import start_ghidra  # noqa: PLC0415

    start_ghidra(paths)
    with open_program(paths.ghidra_projects, program_name) as program:
        hits = find_strings(program, re.compile(pattern))
    for hit in hits:
        functions = ", ".join(hit.function_names) or "-"
        print(f"{hit.address:#010x}  {hit.text!r}")
        print(f"            used by: {functions}")
    return 0


def _run_ghidra_decompile(
    paths: ProjectPaths,
    program_name: str,
    targets: Sequence[str],
) -> int:
    from minicube_tools.ghidra_query import (  # noqa: PLC0415
        decompile_functions,
        open_program,
    )
    from minicube_tools.ghidra_setup import start_ghidra  # noqa: PLC0415

    start_ghidra(paths)
    with open_program(paths.ghidra_projects, program_name) as program:
        decompiled_functions = decompile_functions(program, targets)
    print("\n".join(decompiled_functions))
    return 0


def _run_ghidra_callers(
    paths: ProjectPaths,
    program_name: str,
    targets: Sequence[str],
) -> int:
    from minicube_tools.ghidra_query import (  # noqa: PLC0415
        find_callers,
        open_program,
    )
    from minicube_tools.ghidra_setup import start_ghidra  # noqa: PLC0415

    start_ghidra(paths)
    with open_program(paths.ghidra_projects, program_name) as program:
        for target in targets:
            callers = find_callers(program, target)
            print(f"{target}: {', '.join(callers) or '-'}")
    return 0


def _describe_functions(functions: Sequence[FunctionFingerprint]) -> str:
    descriptions = [
        f"{function.name} ({function.instruction_count} instructions)"
        for function in functions
    ]
    return ", ".join(descriptions) or "-"


def _run_ghidra_diff(
    paths: ProjectPaths,
    old_program_name: str,
    new_program_name: str,
) -> int:
    from minicube_tools.ghidra_query import (  # noqa: PLC0415
        function_fingerprints,
        open_program,
    )
    from minicube_tools.ghidra_setup import start_ghidra  # noqa: PLC0415

    start_ghidra(paths)
    with open_program(paths.ghidra_projects, old_program_name) as program:
        old_functions = function_fingerprints(program)
    with open_program(paths.ghidra_projects, new_program_name) as program:
        new_functions = function_fingerprints(program)
    changes = compare_functions(old_functions, new_functions)
    for change in changes:
        print(f"{change.operation}:")
        print(
            f"  {old_program_name}: "
            f"{_describe_functions(change.old_functions)}"
        )
        print(
            f"  {new_program_name}: "
            f"{_describe_functions(change.new_functions)}"
        )
    print(f"{len(changes)} changes")
    return 0


def _print_progress(done_count: int, total_count: int) -> None:
    if done_count % PROGRESS_STEP == 0 or done_count == total_count:
        print(f"  {done_count}/{total_count} functions", file=sys.stderr)


def _run_ghidra_export(paths: ProjectPaths, program_name: str) -> int:
    from minicube_tools.ghidra_query import (  # noqa: PLC0415
        export_all_functions,
        open_program,
    )
    from minicube_tools.ghidra_setup import start_ghidra  # noqa: PLC0415

    output_path = paths.analysis / program_name / "functions.c"
    start_ghidra(paths)
    with open_program(paths.ghidra_projects, program_name) as program:
        function_count = export_all_functions(
            program, output_path, report_progress=_print_progress
        )
    print(f"{function_count} functions: {output_path}")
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
        description="Study the firmware of the GeekMagic Cube-Max.",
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

    ghidra = commands.add_parser("ghidra", help="Use Ghidra.")
    ghidra_commands = ghidra.add_subparsers(
        dest="ghidra_command", required=True
    )
    ghidra_commands.add_parser(
        "install", help="Extract Ghidra and build its native binaries."
    )
    ghidra_import = ghidra_commands.add_parser(
        "import", help="Import and analyze an ESP32 application image."
    )
    ghidra_import.add_argument("image", type=Path)
    ghidra_import.add_argument(
        "--name", help="Program name (default: file name)."
    )
    ghidra_strings = ghidra_commands.add_parser(
        "strings", help="Find strings and the functions that use them."
    )
    ghidra_strings.add_argument("program")
    ghidra_strings.add_argument("pattern", help="Regular expression.")
    ghidra_decompile = ghidra_commands.add_parser(
        "decompile", help="Decompile functions."
    )
    ghidra_decompile.add_argument("program")
    ghidra_decompile.add_argument(
        "targets", nargs="+", help="Function names or 0x addresses."
    )
    ghidra_callers = ghidra_commands.add_parser(
        "callers", help="Find the functions that call functions."
    )
    ghidra_callers.add_argument("program")
    ghidra_callers.add_argument(
        "targets", nargs="+", help="Function names or 0x addresses."
    )
    ghidra_diff = ghidra_commands.add_parser(
        "diff", help="Find the functions that changed between 2 programs."
    )
    ghidra_diff.add_argument("old_program")
    ghidra_diff.add_argument("new_program")
    ghidra_export = ghidra_commands.add_parser(
        "export", help="Decompile all the functions into work/analysis/."
    )
    ghidra_export.add_argument("program")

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

GHIDRA_COMMANDS: dict[str, CommandRunner] = {
    "install": lambda paths, arguments: _run_ghidra_install(paths),
    "import": lambda paths, arguments: _run_ghidra_import(
        paths, arguments.image, arguments.name
    ),
    "strings": lambda paths, arguments: _run_ghidra_strings(
        paths, arguments.program, arguments.pattern
    ),
    "decompile": lambda paths, arguments: _run_ghidra_decompile(
        paths, arguments.program, arguments.targets
    ),
    "callers": lambda paths, arguments: _run_ghidra_callers(
        paths, arguments.program, arguments.targets
    ),
    "diff": lambda paths, arguments: _run_ghidra_diff(
        paths, arguments.old_program, arguments.new_program
    ),
    "export": lambda paths, arguments: _run_ghidra_export(
        paths, arguments.program
    ),
}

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
    "ghidra": lambda paths, arguments: GHIDRA_COMMANDS[
        arguments.ghidra_command
    ](paths, arguments),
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
