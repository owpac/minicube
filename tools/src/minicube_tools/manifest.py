"""Manifest of the files that minicube-tools downloads."""

import re
import tomllib
import urllib.parse
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from minicube_tools.errors import MinicubeError

__all__ = [
    "DownloadFile",
    "DownloadGroup",
    "ManifestError",
    "load_manifest",
]

SHA256_PATTERN = re.compile(r"[0-9a-f]{64}")
ALLOWED_URL_SCHEME = "https"


class ManifestError(MinicubeError):
    """The manifest of the downloads is not correct."""


@dataclass(frozen=True)
class DownloadFile:
    """One file to download.

    Attributes:
        path: Path of the file, relative to the base URL of its group.
        sha256: Expected SHA-256 of the file, in lowercase hexadecimal.
    """

    path: str
    sha256: str

    @property
    def file_name(self) -> str:
        """Return the name of the local file."""
        return PurePosixPath(self.path).name


@dataclass(frozen=True)
class DownloadGroup:
    """Files that come from the same source.

    Attributes:
        name: Name of the group in the manifest.
        description: Text for the user.
        base_url: URL of the source. It ends with a slash.
        destination: Local folder, relative to the repository root.
        files: Files of the group.
    """

    name: str
    description: str
    base_url: str
    destination: Path
    files: tuple[DownloadFile, ...]

    def url_of(self, download_file: DownloadFile) -> str:
        """Return the URL of a file of the group."""
        return self.base_url + urllib.parse.quote(download_file.path)


def load_manifest(manifest_path: Path) -> dict[str, DownloadGroup]:
    """Load the manifest of the downloads.

    Args:
        manifest_path: TOML file with a `groups` table.

    Returns:
        The groups of files, by name.

    Raises:
        ManifestError: If a value of the manifest is not correct.
    """
    with manifest_path.open("rb") as manifest_file:
        manifest = tomllib.load(manifest_file)
    groups: dict[str, DownloadGroup] = {}
    for group_name, group_table in manifest.get("groups", {}).items():
        groups[group_name] = _parse_group(group_name, group_table)
    return groups


def _parse_group(
    group_name: str,
    group_table: dict[str, object],
) -> DownloadGroup:
    base_url = str(group_table["base_url"])
    _check_base_url(group_name, base_url)
    file_tables = group_table.get("files", [])
    if not isinstance(file_tables, list):
        raise ManifestError(f"Group {group_name!r}: 'files' must be a list.")
    files = tuple(
        _parse_file(group_name, file_table) for file_table in file_tables
    )
    return DownloadGroup(
        name=group_name,
        description=str(group_table.get("description", "")),
        base_url=base_url,
        destination=Path(str(group_table["destination"])),
        files=files,
    )


def _check_base_url(group_name: str, base_url: str) -> None:
    url_scheme = urllib.parse.urlparse(base_url).scheme
    if url_scheme != ALLOWED_URL_SCHEME:
        raise ManifestError(
            f"Group {group_name!r}: the URL must use https: {base_url!r}"
        )
    if not base_url.endswith("/"):
        raise ManifestError(
            f"Group {group_name!r}: the base URL must end with a "
            f"slash: {base_url!r}"
        )


def _parse_file(group_name: str, file_table: object) -> DownloadFile:
    if not isinstance(file_table, dict):
        raise ManifestError(
            f"Group {group_name!r}: each file must be a table."
        )
    path = str(file_table["path"])
    sha256 = str(file_table["sha256"])
    if SHA256_PATTERN.fullmatch(sha256) is None:
        raise ManifestError(
            f"Group {group_name!r}: incorrect SHA-256 for {path!r}: {sha256!r}"
        )
    return DownloadFile(path=path, sha256=sha256)
