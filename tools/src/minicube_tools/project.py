"""Paths of the minicube repository.

Each tool and each file that minicube-tools makes stays in the
repository: `.tools/` for the tools, `work/` for the data. Git ignores
the 2 folders.
"""

from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from minicube_tools.errors import MinicubeError

__all__ = ["ProjectPaths", "ProjectRootError", "find_project_paths"]

ROOT_ENVIRONMENT_VARIABLE = "MINICUBE_ROOT"
MANIFEST_FILE_NAME = "downloads.toml"


class ProjectRootError(MinicubeError):
    """The minicube repository was not found."""


@dataclass(frozen=True)
class ProjectPaths:
    """Folders and files of the minicube repository.

    Attributes:
        root: Root folder of the repository.
    """

    root: Path

    @property
    def manifest(self) -> Path:
        """Return the manifest of the downloads."""
        return self.root / MANIFEST_FILE_NAME

    @property
    def tools(self) -> Path:
        """Return the folder of the local tools and caches."""
        return self.root / ".tools"

    @property
    def downloads(self) -> Path:
        """Return the folder of the downloaded tool archives."""
        return self.tools / "downloads"

    @property
    def work(self) -> Path:
        """Return the folder of the local data."""
        return self.root / "work"

    @property
    def vendor(self) -> Path:
        """Return the folder of the GeekMagic files."""
        return self.work / "vendor"

    @property
    def ghidra_projects(self) -> Path:
        """Return the folder of the Ghidra projects."""
        return self.work / "ghidra"

    @property
    def analysis(self) -> Path:
        """Return the folder of the decompiler output."""
        return self.work / "analysis"

    @property
    def firmware(self) -> Path:
        """Return the folder of the Rust workspace of the firmware."""
        return self.root / "firmware"

    @property
    def firmware_output(self) -> Path:
        """Return the folder of the built firmware images."""
        return self.work / "firmware"

    @property
    def device_configuration(self) -> Path:
        """Return the copy of the configuration file of the device."""
        return self.work / "device/http/.sys/config.json"


def find_project_paths(
    start_folder: Path,
    environment: Mapping[str, str],
) -> ProjectPaths:
    """Find the root of the minicube repository.

    The variable `MINICUBE_ROOT` (set by mise.toml) has priority. If it
    is not set, the function looks for `downloads.toml` in the start
    folder and in its parent folders.

    Args:
        start_folder: Folder where the search starts.
        environment: Environment variables of the process.

    Returns:
        The paths of the repository.

    Raises:
        ProjectRootError: If the repository was not found.
    """
    root_from_environment = environment.get(ROOT_ENVIRONMENT_VARIABLE)
    if root_from_environment:
        return ProjectPaths(root=Path(root_from_environment))
    for folder in (start_folder, *start_folder.parents):
        if (folder / MANIFEST_FILE_NAME).is_file():
            return ProjectPaths(root=folder)
    raise ProjectRootError(
        f"No {MANIFEST_FILE_NAME} in {str(start_folder)!r} or in its "
        "parent folders. Run the command in the minicube repository."
    )
