import hashlib
import io
from pathlib import Path
from typing import BinaryIO

import pytest

from minicube_tools.download import ChecksumError, download_file

CONTENTS = b"firmware bytes"
CONTENTS_SHA256 = hashlib.sha256(CONTENTS).hexdigest()


class FakeOpener:
    """Give fixed contents for each URL, and record the URLs."""

    def __init__(self, contents: bytes) -> None:
        """Keep the contents to give."""
        self.contents = contents
        self.opened_urls: list[str] = []

    def __call__(self, url: str) -> BinaryIO:
        """Record the URL and return the contents."""
        self.opened_urls.append(url)
        return io.BytesIO(self.contents)


def test_download_file_writes_a_correct_file(tmp_path: Path) -> None:
    target_path = tmp_path / "sub" / "file.bin"
    opener = FakeOpener(CONTENTS)

    is_downloaded = download_file(
        "https://example.com/file.bin",
        target_path,
        CONTENTS_SHA256,
        open_url=opener,
    )

    assert is_downloaded is True
    assert target_path.read_bytes() == CONTENTS


def test_download_file_keeps_a_correct_existing_file(tmp_path: Path) -> None:
    target_path = tmp_path / "file.bin"
    target_path.write_bytes(CONTENTS)
    opener = FakeOpener(CONTENTS)

    is_downloaded = download_file(
        "https://example.com/file.bin",
        target_path,
        CONTENTS_SHA256,
        open_url=opener,
    )

    assert is_downloaded is False
    assert opener.opened_urls == []


def test_download_file_refuses_incorrect_contents(tmp_path: Path) -> None:
    target_path = tmp_path / "file.bin"
    opener = FakeOpener(b"other bytes")

    with pytest.raises(ChecksumError, match="Incorrect SHA-256"):
        download_file(
            "https://example.com/file.bin",
            target_path,
            CONTENTS_SHA256,
            open_url=opener,
        )

    assert not target_path.exists()
    assert not (tmp_path / "file.bin.part").exists()
