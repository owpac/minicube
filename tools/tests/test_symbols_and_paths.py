from pathlib import Path

import pytest

from minicube_tools.linker_symbols import LinkerSymbol, parse_linker_symbols
from minicube_tools.memory_map import UnknownRegionError, find_region
from minicube_tools.project import ProjectRootError, find_project_paths


def test_parse_linker_symbols_reads_provide_lines() -> None:
    linker_script = """
/* Comment */
PROVIDE ( UART0 = 0x3ff40000 );
PROVIDE(SPI1=0x3FF42000);
"""

    symbols = parse_linker_symbols(linker_script)

    assert symbols == [
        LinkerSymbol(name="UART0", address=0x3FF4_0000),
        LinkerSymbol(name="SPI1", address=0x3FF4_2000),
    ]


@pytest.mark.parametrize(
    ("address", "region_name"),
    [
        (0x3F40_0020, "drom"),
        (0x3FFB_DB60, "dram"),
        (0x4000_C2C8, "rom"),
        (0x4008_380C, "iram"),
        (0x400D_0020, "irom"),
    ],
    ids=["drom", "dram", "rom", "iram", "irom"],
)
def test_find_region_returns_the_region_of_an_address(
    address: int, region_name: str
) -> None:
    assert find_region(address).name == region_name


def test_find_region_refuses_an_unknown_address() -> None:
    with pytest.raises(UnknownRegionError, match="0x00000010"):
        find_region(0x10)


def test_find_project_paths_uses_the_environment_first(
    tmp_path: Path,
) -> None:
    paths = find_project_paths(tmp_path, {"MINICUBE_ROOT": "/repository"})

    assert paths.root == Path("/repository")


def test_find_project_paths_finds_the_manifest_in_a_parent(
    tmp_path: Path,
) -> None:
    (tmp_path / "downloads.toml").write_text("", encoding="utf-8")
    start_folder = tmp_path / "tools" / "src"
    start_folder.mkdir(parents=True)

    paths = find_project_paths(start_folder, {})

    assert paths.root == tmp_path
    assert paths.vendor == tmp_path / "work" / "vendor"


def test_find_project_paths_refuses_a_folder_without_manifest() -> None:
    # The root folder has no parent. tmp_path can be in the repository,
    # because mise.toml sets TMPDIR to .tools/tmp/.
    with pytest.raises(ProjectRootError, match=r"No downloads\.toml"):
        find_project_paths(Path("/"), {})
