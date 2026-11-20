from pathlib import Path

import pytest

from minicube_tools.firmware_build import (
    FirmwareBuildError,
    WifiCredentials,
    build_firmware_image,
    load_wifi_credentials,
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
