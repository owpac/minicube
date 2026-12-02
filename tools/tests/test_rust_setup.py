from pathlib import Path

import pytest

from minicube_tools.manifest import load_manifest
from minicube_tools.project import ProjectPaths
from minicube_tools.rust_setup import (
    PLATFORM_DOWNLOADS,
    RustSetupError,
    downloads_for_platform,
    isolated_environment,
    read_export_file,
    rust_environment,
)


@pytest.fixture
def paths(tmp_path: Path) -> ProjectPaths:
    return ProjectPaths(root=tmp_path)


def test_isolated_environment_keeps_the_rust_files_in_tools(
    paths: ProjectPaths,
) -> None:
    environment = isolated_environment(paths, {"PATH": "/usr/bin"})

    tools = paths.root / ".tools"
    assert environment["HOME"] == str(tools / "home")
    assert environment["RUSTUP_HOME"] == str(tools / "rustup")
    assert environment["CARGO_HOME"] == str(tools / "cargo")
    assert environment["PIP_CACHE_DIR"] == str(tools / "pip-cache")
    assert environment["IDF_TOOLS_PATH"] == str(tools / "espressif")
    assert (
        environment["ESP_IDF_TOOLS_INSTALL_DIR"]
        == f"custom:{tools / 'espressif'}"
    )
    assert environment["CARGO_TARGET_DIR"] == str(
        paths.root / "work/firmware/target"
    )


def test_isolated_environment_puts_the_repository_cargo_first_in_path(
    paths: ProjectPaths,
) -> None:
    environment = isolated_environment(paths, {"PATH": "/usr/bin:/bin"})

    cargo_bin = paths.root / ".tools/cargo/bin"
    assert environment["PATH"] == f"{cargo_bin}:/usr/bin:/bin"


def test_isolated_environment_drops_the_rust_variables_of_the_caller(
    paths: ProjectPaths,
) -> None:
    caller_environment = {
        "PATH": "/usr/bin",
        "RUSTUP_TOOLCHAIN": "stable",
        "CARGO_BUILD_TARGET": "aarch64-apple-darwin",
        "RUSTFLAGS": "-C debuginfo=2",
        "IDF_PATH": "/home/user/esp-idf",
        "ESP_IDF_VERSION": "v4.4",
        "LANG": "en_US.UTF-8",
    }

    environment = isolated_environment(paths, caller_environment)

    assert "RUSTUP_TOOLCHAIN" not in environment
    assert "CARGO_BUILD_TARGET" not in environment
    assert "RUSTFLAGS" not in environment
    assert "IDF_PATH" not in environment
    assert "ESP_IDF_VERSION" not in environment
    assert environment["LANG"] == "en_US.UTF-8"


def test_isolated_environment_removes_the_virtual_environment(
    paths: ProjectPaths,
) -> None:
    caller_environment = {
        "PATH": "/project/.venv/bin:/usr/bin",
        "VIRTUAL_ENV": "/project/.venv",
    }

    environment = isolated_environment(paths, caller_environment)

    cargo_bin = paths.root / ".tools/cargo/bin"
    assert environment["PATH"] == f"{cargo_bin}:/usr/bin"
    assert "VIRTUAL_ENV" not in environment


def test_read_export_file_reads_the_export_lines() -> None:
    export_text = (
        '# Comment\nexport LIBCLANG_PATH="/tools/esp-clang/lib"\necho done\n'
    )

    variables = read_export_file(export_text)

    assert variables == {"LIBCLANG_PATH": "/tools/esp-clang/lib"}


def test_rust_environment_refuses_a_missing_toolchain(
    paths: ProjectPaths,
) -> None:
    with pytest.raises(RustSetupError, match="rust install"):
        rust_environment(paths, {"PATH": "/usr/bin"})


def test_rust_environment_adds_the_libclang_of_the_toolchain(
    paths: ProjectPaths,
) -> None:
    rust_folder = paths.root / ".tools/rust"
    rust_folder.mkdir(parents=True)
    (rust_folder / "esp-toolchain-version").write_text(
        "1.100.0.0\n", encoding="utf-8"
    )
    (rust_folder / "export-esp.sh").write_text(
        'export LIBCLANG_PATH="/tools/esp-clang/lib"\n', encoding="utf-8"
    )

    environment = rust_environment(paths, {"PATH": "/usr/bin"})

    assert environment["LIBCLANG_PATH"] == "/tools/esp-clang/lib"


def test_rust_environment_refuses_another_toolchain_version(
    paths: ProjectPaths,
) -> None:
    rust_folder = paths.root / ".tools/rust"
    rust_folder.mkdir(parents=True)
    (rust_folder / "esp-toolchain-version").write_text(
        "1.0.0.0\n", encoding="utf-8"
    )
    (rust_folder / "export-esp.sh").write_text(
        'export LIBCLANG_PATH="/tools/esp-clang/lib"\n', encoding="utf-8"
    )

    with pytest.raises(RustSetupError, match="rust install"):
        rust_environment(paths, {"PATH": "/usr/bin"})


@pytest.mark.parametrize(
    ("system", "machine", "espup_name", "subfolder"),
    [
        ("Darwin", "arm64", "espup-aarch64-apple-darwin", None),
        (
            "Linux",
            "x86_64",
            "espup-x86_64-unknown-linux-gnu",
            "linux-x86_64",
        ),
    ],
    ids=["macos-arm64", "linux-x86_64"],
)
def test_downloads_for_platform_gives_the_files_of_the_platform(
    system: str, machine: str, espup_name: str, subfolder: str | None
) -> None:
    downloads = downloads_for_platform(system, machine)

    assert downloads.espup_name == espup_name
    assert downloads.subfolder == subfolder


def test_downloads_for_platform_refuses_an_unknown_platform() -> None:
    with pytest.raises(RustSetupError, match="'Linux', 'aarch64'"):
        downloads_for_platform("Linux", "aarch64")


def test_platform_downloads_folder_is_in_the_downloads_folder(
    paths: ProjectPaths,
) -> None:
    linux_downloads = downloads_for_platform("Linux", "x86_64")
    macos_downloads = downloads_for_platform("Darwin", "arm64")

    assert linux_downloads.folder(paths) == (
        paths.root / ".tools/downloads/linux-x86_64"
    )
    assert macos_downloads.folder(paths) == paths.root / ".tools/downloads"


def test_platform_downloads_groups_exist_in_the_manifest() -> None:
    manifest_path = Path(__file__).parents[2] / "downloads.toml"
    groups = load_manifest(manifest_path)

    for downloads in PLATFORM_DOWNLOADS.values():
        group_names = (
            downloads.rustup_group,
            downloads.espup_group,
            downloads.ldproxy_group,
        )
        assert set(group_names) <= set(groups)
