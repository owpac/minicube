from pathlib import Path

import pytest

from minicube_tools.manifest import ManifestError, load_manifest

VALID_SHA256 = "a" * 64


def _write_manifest(tmp_path: Path, text: str) -> Path:
    manifest_path = tmp_path / "downloads.toml"
    manifest_path.write_text(text, encoding="utf-8")
    return manifest_path


def test_load_manifest_reads_groups_and_files(tmp_path: Path) -> None:
    manifest_path = _write_manifest(
        tmp_path,
        f"""
[groups.vendor]
description = "Vendor files"
base_url = "https://example.com/files/"
destination = "work/vendor"

[[groups.vendor.files]]
path = "folder/My File.bin"
sha256 = "{VALID_SHA256}"
""",
    )

    groups = load_manifest(manifest_path)

    group = groups["vendor"]
    assert group.destination == Path("work/vendor")
    assert group.files[0].file_name == "My File.bin"
    assert (
        group.url_of(group.files[0])
        == "https://example.com/files/folder/My%20File.bin"
    )


@pytest.mark.parametrize(
    ("base_url", "message"),
    [
        ("http://example.com/", "https"),
        ("https://example.com/files", "slash"),
    ],
    ids=["http-url", "no-final-slash"],
)
def test_load_manifest_refuses_an_incorrect_base_url(
    tmp_path: Path, base_url: str, message: str
) -> None:
    manifest_path = _write_manifest(
        tmp_path,
        f"""
[groups.vendor]
base_url = "{base_url}"
destination = "work/vendor"
""",
    )

    with pytest.raises(ManifestError, match=message):
        load_manifest(manifest_path)


def test_load_manifest_refuses_an_incorrect_sha256(tmp_path: Path) -> None:
    manifest_path = _write_manifest(
        tmp_path,
        """
[groups.vendor]
base_url = "https://example.com/"
destination = "work/vendor"

[[groups.vendor.files]]
path = "file.bin"
sha256 = "ABC"
""",
    )

    with pytest.raises(ManifestError, match="incorrect SHA-256"):
        load_manifest(manifest_path)


@pytest.mark.parametrize(
    ("manifest_text", "message"),
    [
        ("[groups.vendor\n", "not correct TOML"),
        (
            '[groups.vendor]\nbase_url = "https://example.com/"\n',
            "'destination' must be a text value",
        ),
        (
            '[groups.vendor]\nbase_url = "https://example.com/"\n'
            'destination = "/tmp/outside"\n',
            "relative path in the repository",
        ),
        (
            '[groups.vendor]\nbase_url = "https://example.com/"\n'
            'destination = "work/../.."\n',
            "relative path in the repository",
        ),
        (
            '[groups.vendor]\nbase_url = "https://example.com/"\n'
            'destination = "work"\n'
            f'[[groups.vendor.files]]\npath = "a/f.bin"\n'
            f'sha256 = "{VALID_SHA256}"\n'
            f'[[groups.vendor.files]]\npath = "b/f.bin"\n'
            f'sha256 = "{VALID_SHA256}"\n',
            "same name",
        ),
    ],
    ids=[
        "incorrect-toml",
        "missing-destination",
        "absolute-destination",
        "parent-destination",
        "same-file-name",
    ],
)
def test_load_manifest_refuses_an_incorrect_manifest(
    tmp_path: Path, manifest_text: str, message: str
) -> None:
    manifest_path = _write_manifest(tmp_path, manifest_text)

    with pytest.raises(ManifestError, match=message):
        load_manifest(manifest_path)
