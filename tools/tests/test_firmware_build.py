from pathlib import Path

import pytest

from minicube_tools.firmware_build import (
    FirmwareBuildError,
    WifiCredentials,
    build_firmware_image,
    load_wifi_credentials,
    package_environment,
    wifi_environment,
)
from minicube_tools.project import ProjectPaths


def _write_configuration(tmp_path: Path, text: str) -> Path:
    configuration_path = tmp_path / "config.json"
    configuration_path.write_text(text, encoding="utf-8")
    return configuration_path


def test_load_wifi_credentials_reads_the_keys_a_and_p(tmp_path: Path) -> None:
    configuration_path = _write_configuration(
        tmp_path, '{"a": "demo-network", "p": "demo-password"}'
    )

    credentials = load_wifi_credentials(configuration_path)

    assert credentials.ssid == "demo-network"
    assert credentials.password == "demo-password"


def test_wifi_credentials_text_hides_the_values() -> None:
    credentials = WifiCredentials(
        ssid="demo-network", password="demo-password"
    )

    credentials_text = repr(credentials)

    assert "demo-network" not in credentials_text
    assert "demo-password" not in credentials_text


def test_load_wifi_credentials_refuses_a_missing_file(tmp_path: Path) -> None:
    with pytest.raises(FirmwareBuildError, match="is missing"):
        load_wifi_credentials(tmp_path / "config.json")


@pytest.mark.parametrize(
    ("configuration_text", "message"),
    [
        ('{"a": "demo-network"}', "the key 'p'"),
        ('{"a": "", "p": "demo-password"}', "the key 'a'"),
        ('{"a": 12, "p": "demo-password"}', "the key 'a'"),
        ('["demo-network"]', "JSON object"),
        ('{"a": "demo-network"', "not correct JSON"),
        (f'{{"a": "{"n" * 33}", "p": "demo-password"}}', "more than 32"),
        (f'{{"a": "demo-network", "p": "{"p" * 65}"}}', "more than 64"),
    ],
    ids=[
        "missing-password",
        "empty-name",
        "number-name",
        "not-an-object",
        "bad-json",
        "long-name",
        "long-password",
    ],
)
def test_load_wifi_credentials_refuses_an_incorrect_file(
    tmp_path: Path, configuration_text: str, message: str
) -> None:
    configuration_path = _write_configuration(tmp_path, configuration_text)

    with pytest.raises(FirmwareBuildError, match=message):
        load_wifi_credentials(configuration_path)


def test_load_wifi_credentials_error_hides_the_values(tmp_path: Path) -> None:
    configuration_path = _write_configuration(
        tmp_path, '{"a": "demo-network", "p": 12, "x": "demo-password"'
    )

    with pytest.raises(FirmwareBuildError) as error_info:
        load_wifi_credentials(configuration_path)

    assert "demo-network" not in str(error_info.value)
    assert "demo-password" not in str(error_info.value)


def test_build_firmware_image_refuses_an_unknown_package(
    tmp_path: Path,
) -> None:
    credentials = WifiCredentials(
        ssid="demo-network", password="demo-password"
    )

    with pytest.raises(FirmwareBuildError, match="Unknown firmware package"):
        build_firmware_image(
            ProjectPaths(root=tmp_path), "other", credentials, {}
        )


def _write_settings(paths: ProjectPaths, *relative_paths: str) -> None:
    for relative_path in relative_paths:
        settings_path = paths.firmware / relative_path
        settings_path.parent.mkdir(parents=True, exist_ok=True)
        settings_path.write_text("CONFIG_DEMO=y\n", encoding="utf-8")


def test_package_environment_keeps_the_environment_of_rescue(
    tmp_path: Path,
) -> None:
    paths = ProjectPaths(root=tmp_path)
    environment = {"CARGO_TARGET_DIR": "/demo/target", "PATH": "/demo/bin"}

    result = package_environment(paths, "minicube-rescue", environment)

    assert result == {
        "CARGO_TARGET_DIR": "/demo/target",
        "PATH": "/demo/bin",
    }


def test_package_environment_adds_the_settings_of_the_bench(
    tmp_path: Path,
) -> None:
    paths = ProjectPaths(root=tmp_path)
    _write_settings(paths, "sdkconfig.defaults", "bench/sdkconfig.defaults")
    environment = {"CARGO_TARGET_DIR": "/demo/target", "PATH": "/demo/bin"}

    result = package_environment(paths, "minicube-bench", environment)

    assert result == {
        "CARGO_TARGET_DIR": str(
            tmp_path / "work/firmware/target-minicube-bench"
        ),
        "ESP_IDF_SDKCONFIG_DEFAULTS": (
            f"{tmp_path / 'firmware/sdkconfig.defaults'};"
            f"{tmp_path / 'firmware/bench/sdkconfig.defaults'}"
        ),
        "ESP_IDF_SYS_ROOT_CRATE": "minicube-bench",
        "CARGO_WORKSPACE_DIR": str(tmp_path / "firmware"),
        "PATH": "/demo/bin",
    }


def test_package_environment_adds_the_settings_of_minicube(
    tmp_path: Path,
) -> None:
    paths = ProjectPaths(root=tmp_path)
    _write_settings(paths, "sdkconfig.defaults", "minicube/sdkconfig.defaults")
    environment = {"CARGO_TARGET_DIR": "/demo/target", "PATH": "/demo/bin"}

    result = package_environment(paths, "minicube", environment)

    assert result == {
        "CARGO_TARGET_DIR": str(tmp_path / "work/firmware/target-minicube"),
        "ESP_IDF_SDKCONFIG_DEFAULTS": (
            f"{tmp_path / 'firmware/sdkconfig.defaults'};"
            f"{tmp_path / 'firmware/minicube/sdkconfig.defaults'}"
        ),
        "ESP_IDF_SYS_ROOT_CRATE": "minicube",
        "CARGO_WORKSPACE_DIR": str(tmp_path / "firmware"),
        "PATH": "/demo/bin",
    }


def test_package_environment_refuses_missing_bench_settings(
    tmp_path: Path,
) -> None:
    paths = ProjectPaths(root=tmp_path)
    _write_settings(paths, "sdkconfig.defaults")

    with pytest.raises(FirmwareBuildError, match=r"bench/sdkconfig\.defaults"):
        package_environment(paths, "minicube-bench", {})


def test_wifi_environment_removes_the_wifi_of_minicube() -> None:
    credentials = WifiCredentials(
        ssid="demo-network", password="demo-password"
    )
    environment = {
        "MINICUBE_WIFI_SSID": "shell-network",
        "MINICUBE_WIFI_PASSWORD": "shell-password",
        "PATH": "/demo/bin",
    }

    result = wifi_environment("minicube", credentials, environment)

    assert result == {"PATH": "/demo/bin"}


def test_wifi_environment_adds_the_wifi_of_the_rescue_firmware() -> None:
    credentials = WifiCredentials(
        ssid="demo-network", password="demo-password"
    )

    result = wifi_environment(
        "minicube-rescue", credentials, {"PATH": "/demo/bin"}
    )

    assert result == {
        "MINICUBE_WIFI_SSID": "demo-network",
        "MINICUBE_WIFI_PASSWORD": "demo-password",
        "PATH": "/demo/bin",
    }


def test_wifi_environment_refuses_the_bench_without_wifi() -> None:
    with pytest.raises(FirmwareBuildError, match="needs the Wi-Fi network"):
        wifi_environment("minicube-bench", None, {})
