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
    try:
        with manifest_path.open("rb") as manifest_file:
            manifest = tomllib.load(manifest_file)
    except tomllib.TOMLDecodeError as error:
        raise ManifestError(
            f"{str(manifest_path)!r} is not correct TOML: {error}"
        ) from error
    group_tables = manifest.get("groups", {})
    if not isinstance(group_tables, dict):
        raise ManifestError("'groups' must be a table.")
    groups: dict[str, DownloadGroup] = {}
    for group_name, group_table in group_tables.items():
        groups[group_name] = _parse_group(group_name, group_table)
    return groups


def _required_text(table: dict[str, object], key: str, owner: str) -> str:
    value = table.get(key)
    if not isinstance(value, str):
        raise ManifestError(f"{owner}: {key!r} must be a text value.")
    return value


def _check_destination(group_name: str, destination: Path) -> None:
    # The destination must stay in the repository.
    if destination.is_absolute() or ".." in destination.parts:
        raise ManifestError(
            f"Group {group_name!r}: the destination must be a relative "
            f"path in the repository: {str(destination)!r}"
        )


def _parse_group(group_name: str, group_table: object) -> DownloadGroup:
    owner = f"Group {group_name!r}"
    if not isinstance(group_table, dict):
        raise ManifestError(f"{owner}: the group must be a table.")
    base_url = _required_text(group_table, "base_url", owner)
    _check_base_url(group_name, base_url)
    destination = Path(_required_text(group_table, "destination", owner))
    _check_destination(group_name, destination)
    file_tables = group_table.get("files", [])
    if not isinstance(file_tables, list):
        raise ManifestError(f"{owner}: 'files' must be a list.")
    files = tuple(
        _parse_file(group_name, file_table) for file_table in file_tables
    )
    file_names = [download_file.file_name for download_file in files]
    if len(set(file_names)) != len(file_names):
        raise ManifestError(f"{owner}: 2 files have the same name.")
    return DownloadGroup(
        name=group_name,
        description=str(group_table.get("description", "")),
        base_url=base_url,
        destination=destination,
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
    owner = f"Group {group_name!r}"
    path = _required_text(file_table, "path", owner)
    sha256 = _required_text(file_table, "sha256", owner)
    if PurePosixPath(path).name in {"", ".", ".."}:
        raise ManifestError(f"{owner}: incorrect file path {path!r}.")
    if SHA256_PATTERN.fullmatch(sha256) is None:
        raise ManifestError(
            f"Group {group_name!r}: incorrect SHA-256 for {path!r}: {sha256!r}"
        )
    return DownloadFile(path=path, sha256=sha256)
