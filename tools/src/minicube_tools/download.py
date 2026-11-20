"""Download of files with a check of their SHA-256."""

import hashlib
import shutil
import urllib.error
import urllib.request
from collections.abc import Callable
from pathlib import Path
from typing import BinaryIO

from minicube_tools.errors import MinicubeError

__all__ = [
    "ChecksumError",
    "DownloadError",
    "UrlOpener",
    "download_file",
    "open_https_url",
    "sha256_of_file",
]

CHUNK_SIZE_BYTES = 1024 * 1024
DOWNLOAD_TIMEOUT_SECONDS = 120

type UrlOpener = Callable[[str], BinaryIO]


class ChecksumError(MinicubeError):
    """A downloaded file has an incorrect SHA-256."""


class DownloadError(MinicubeError):
    """A file cannot be downloaded."""


def open_https_url(url: str) -> BinaryIO:
    """Open an https URL for reading.

    Args:
        url: URL to open. The manifest accepts only https URLs.

    Returns:
        The response, as a binary file.
    """
    # The manifest checks that each URL uses https (S310).
    response: BinaryIO = urllib.request.urlopen(  # noqa: S310
        url, timeout=DOWNLOAD_TIMEOUT_SECONDS
    )
    return response


def sha256_of_file(file_path: Path) -> str:
    """Return the SHA-256 of a file, in lowercase hexadecimal."""
    digest = hashlib.sha256()
    with file_path.open("rb") as input_file:
        while chunk := input_file.read(CHUNK_SIZE_BYTES):
            digest.update(chunk)
    return digest.hexdigest()


def download_file(
    url: str,
    target_path: Path,
    expected_sha256: str,
    *,
    open_url: UrlOpener = open_https_url,
) -> bool:
    """Download a file, then check its SHA-256.

    If the target file exists with the expected SHA-256, the function
    does not download it again. The function writes to a temporary
    `.part` file first, so an interrupted download never gives a target
    file with incorrect contents.

    Args:
        url: Source of the file.
        target_path: Local file to write.
        expected_sha256: Expected SHA-256, in lowercase hexadecimal.
        open_url: Function that opens the URL.

    Returns:
        True if the function downloaded the file, False if the file
        was already present and correct.

    Raises:
        ChecksumError: If the downloaded file has another SHA-256.
        DownloadError: If the network or the server gives an error.
    """
    is_present = target_path.is_file()
    if is_present and sha256_of_file(target_path) == expected_sha256:
        return False
    target_path.parent.mkdir(parents=True, exist_ok=True)
    partial_path = target_path.with_name(f"{target_path.name}.part")
    try:
        with open_url(url) as response, partial_path.open("wb") as output:
            shutil.copyfileobj(response, output, CHUNK_SIZE_BYTES)
    except (urllib.error.URLError, TimeoutError, ConnectionError) as error:
        partial_path.unlink(missing_ok=True)
        raise DownloadError(f"Cannot download {url!r}: {error}") from error
    actual_sha256 = sha256_of_file(partial_path)
    if actual_sha256 != expected_sha256:
        partial_path.unlink()
        raise ChecksumError(
            f"Incorrect SHA-256 for {url!r}: expected "
            f"{expected_sha256!r}, received {actual_sha256!r}."
        )
    partial_path.replace(target_path)
    return True
