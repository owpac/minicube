"""Test of the release candidate of minicube on the device.

The release pull request of GitHub builds a candidate: the artifact
`release-files-<version>-<key>`, with `minicube.bin`,
`minicube.bin.sha256` and `minicube.elf`. This module downloads the
newest candidate with the GitHub CLI (`gh`), checks it, installs it on
the device with `POST /ota`, and waits for the validation of the new
version. It does not merge and does not change the pull request.
"""

import base64
import json
import subprocess
import time
import urllib.error
import urllib.request
import zipfile
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Protocol

from minicube_tools.download import sha256_of_file
from minicube_tools.errors import MinicubeError
from minicube_tools.image import load_firmware_image

__all__ = [
    "CANDIDATE_FILES",
    "DEFAULT_REPOSITORY",
    "Candidate",
    "Clock",
    "Device",
    "DeviceClient",
    "ReleaseTestError",
    "SystemClock",
    "check_candidate",
    "find_candidate",
    "install_and_validate",
    "read_release_version",
    "run_gh",
    "running_ota_state",
    "running_version",
    "save_candidate",
]

DEFAULT_REPOSITORY = "owpac/minicube"
RELEASE_BRANCH = "release"
ARTIFACT_PREFIX = "release-files-"
IMAGE_NAME = "minicube.bin"
CHECKSUM_NAME = "minicube.bin.sha256"
ELF_NAME = "minicube.elf"
CANDIDATE_FILES = (IMAGE_NAME, CHECKSUM_NAME, ELF_NAME)
APPLICATION_NAME = "minicube"
VALID_STATE = "valid"
OTA_STATE_PREFIX = "OTA state of the running partition: "
GH_TIMEOUT_SECONDS = 300
OTA_TIMEOUT_SECONDS = 180
REPORT_TIMEOUT_SECONDS = 10
# The new version validates itself after 2 min. The limit keeps a
# margin for the restart and the first cycle.
VALIDATION_LIMIT_SECONDS = 480
POLL_INTERVAL_SECONDS = 10
# After the validation, the next cycles can bring an update from the
# server: the command reads the version 2 more times.
CONFIRMATION_CHECKS = 2
CONFIRMATION_INTERVAL_SECONDS = 30

type GhRunner = Callable[[Sequence[str]], bytes]


class ReleaseTestError(MinicubeError):
    """The candidate cannot be tested on the device."""


@dataclass(frozen=True)
class Candidate:
    """Artifact of a release candidate on GitHub.

    Attributes:
        name: Name of the artifact.
        artifact_id: Identifier of the artifact.
        run_id: Identifier of the run that made the artifact.
        version: Version of the release.
    """

    name: str
    artifact_id: int
    run_id: int
    version: str


def run_gh(arguments: Sequence[str]) -> bytes:
    """Run the GitHub CLI and return its output.

    Args:
        arguments: Arguments after `gh`.

    Returns:
        The standard output of the command.

    Raises:
        ReleaseTestError: If `gh` is missing or stops with an error.
    """
    try:
        completed = subprocess.run(
            ["gh", *arguments],
            capture_output=True,
            check=False,
            timeout=GH_TIMEOUT_SECONDS,
        )
    except FileNotFoundError as error:
        raise ReleaseTestError(
            "The GitHub CLI `gh` is missing. Install it, then run "
            "`gh auth login`."
        ) from error
    if completed.returncode != 0:
        message = completed.stderr.decode("utf-8", "replace").strip()
        raise ReleaseTestError(f"`gh {arguments[0]}` stopped: {message}")
    return completed.stdout


def read_release_version(repository: str, run: GhRunner) -> str:
    """Read the version of the open release pull request.

    Args:
        repository: The GitHub repository, `<owner>/<name>`.
        run: Function that runs `gh` and returns its output.

    Returns:
        The version of `VERSION` on the branch `release`.
    """
    output = run(
        [
            "api",
            f"repos/{repository}/contents/VERSION?ref={RELEASE_BRANCH}",
        ]
    )
    content = json.loads(output)["content"]
    return base64.b64decode(content).decode("utf-8").strip()


def _is_release_candidate(artifact: dict[str, object], prefix: str) -> bool:
    workflow_run = artifact.get("workflow_run")
    if not isinstance(workflow_run, dict):
        return False
    name = artifact.get("name")
    return (
        isinstance(name, str)
        and name.startswith(prefix)
        and artifact.get("expired") is False
        and workflow_run.get("head_branch") == RELEASE_BRANCH
    )


def find_candidate(
    repository: str,
    version: str,
    run: GhRunner,
    *,
    artifact_name: str | None = None,
) -> Candidate:
    """Find the newest candidate of a version.

    Args:
        repository: The GitHub repository, `<owner>/<name>`.
        version: The version of the release pull request.
        run: Function that runs `gh` and returns its output.
        artifact_name: The name of one artifact, or `None` for the
            newest candidate of the version.

    Returns:
        The candidate.

    Raises:
        ReleaseTestError: If no candidate of the version exists.
    """
    output = run(["api", f"repos/{repository}/actions/artifacts?per_page=100"])
    artifacts = json.loads(output)["artifacts"]
    prefix = f"{ARTIFACT_PREFIX}{version}-"
    candidates = [
        artifact
        for artifact in artifacts
        if _is_release_candidate(artifact, prefix)
    ]
    if artifact_name is not None:
        candidates = [
            artifact
            for artifact in candidates
            if artifact["name"] == artifact_name
        ]
    if not candidates:
        raise ReleaseTestError(
            f"No candidate {prefix}* of the branch {RELEASE_BRANCH!r} in "
            f"{repository!r}. Wait for the end of the build of the release "
            "pull request."
        )
    newest = max(candidates, key=lambda artifact: artifact["created_at"])
    return Candidate(
        name=newest["name"],
        artifact_id=newest["id"],
        run_id=newest["workflow_run"]["id"],
        version=version,
    )


def save_candidate(
    repository: str,
    candidate: Candidate,
    folder: Path,
    run: GhRunner,
) -> Path:
    """Download the files of a candidate.

    Args:
        repository: The GitHub repository, `<owner>/<name>`.
        candidate: The candidate to download.
        folder: Parent folder of the files, for example
            `work/release-test`.
        run: Function that runs `gh` and returns its output.

    Returns:
        The folder of the files: `<folder>/<name of the candidate>`.

    Raises:
        ReleaseTestError: If the archive has other files than the files
            of a candidate.
    """
    archive_bytes = run(
        [
            "api",
            f"repos/{repository}/actions/artifacts/"
            f"{candidate.artifact_id}/zip",
        ]
    )
    candidate_folder = folder / candidate.name
    candidate_folder.mkdir(parents=True, exist_ok=True)
    archive_path = candidate_folder / "candidate.zip"
    archive_path.write_bytes(archive_bytes)
    with zipfile.ZipFile(archive_path) as archive:
        member_names = sorted(archive.namelist())
        if member_names != sorted(CANDIDATE_FILES):
            raise ReleaseTestError(
                f"The candidate {candidate.name!r} has the files "
                f"{member_names!r}, not {sorted(CANDIDATE_FILES)!r}."
            )
        archive.extractall(candidate_folder)
    archive_path.unlink()
    return candidate_folder


def check_candidate(candidate_folder: Path, version: str) -> Path:
    """Check the image of a candidate.

    Args:
        candidate_folder: Folder with the files of the candidate.
        version: The expected version.

    Returns:
        The path of `minicube.bin`.

    Raises:
        ReleaseTestError: If the SHA-256 or the version of the image is
            not correct.
    """
    image_path = candidate_folder / IMAGE_NAME
    checksum_text = (candidate_folder / CHECKSUM_NAME).read_text(
        encoding="utf-8"
    )
    expected_sha256 = checksum_text.split()[0].lower()
    actual_sha256 = sha256_of_file(image_path)
    if actual_sha256 != expected_sha256:
        raise ReleaseTestError(
            f"{str(image_path)!r} has the SHA-256 {actual_sha256!r}, and "
            f"{CHECKSUM_NAME} gives {expected_sha256!r}."
        )
    image_version = load_firmware_image(image_path).app_description.version
    if image_version != version:
        raise ReleaseTestError(
            f"The image has the version {image_version!r}, and the release "
            f"pull request gives {version!r}."
        )
    return image_path


class Device(Protocol):
    """The endpoints of the device that the test uses."""

    def report(self) -> str:
        """Return the text report of `GET /`."""
        ...

    def install(self, image: bytes) -> str:
        """Send an image to `POST /ota?confirm=yes`."""
        ...


@dataclass(frozen=True)
class DeviceClient:
    """HTTP client of the endpoints of the device.

    Attributes:
        address: Host name or IP address of the device.
    """

    address: str

    def report(self) -> str:
        """Return the text report of `GET /`.

        Raises:
            OSError: If the device does not answer.
        """
        with urllib.request.urlopen(
            f"http://{self.address}/", timeout=REPORT_TIMEOUT_SECONDS
        ) as response:
            body: bytes = response.read()
        return body.decode("utf-8", "replace")

    def install(self, image: bytes) -> str:
        """Send an image to `POST /ota?confirm=yes`.

        Returns:
            The text of the answer.

        Raises:
            ReleaseTestError: If the device refuses the image.
        """
        request = urllib.request.Request(
            f"http://{self.address}/ota?confirm=yes",
            data=image,
            method="POST",
        )
        try:
            with urllib.request.urlopen(  # noqa: S310
                request, timeout=OTA_TIMEOUT_SECONDS
            ) as response:
                body: bytes = response.read()
        except urllib.error.HTTPError as error:
            answer = error.read().decode("utf-8", "replace").strip()
            raise ReleaseTestError(
                f"The device answered {error.code} to /ota: {answer}"
            ) from error
        return body.decode("utf-8", "replace")


def running_version(report: str) -> str | None:
    """Return the version of the first line `minicube <version>`."""
    first_line = report.splitlines()[0] if report else ""
    name, _, version = first_line.partition(" ")
    if name != APPLICATION_NAME or not version:
        return None
    return version.strip()


def running_ota_state(report: str) -> str | None:
    """Return the OTA state of the running partition of a report."""
    for line in report.splitlines():
        if line.startswith(OTA_STATE_PREFIX):
            return line.removeprefix(OTA_STATE_PREFIX).strip()
    return None


class Clock(Protocol):
    """The clock of the waits of the test."""

    def time(self) -> float:
        """Return a time in seconds."""
        ...

    def sleep(self, seconds: float) -> None:
        """Wait a number of seconds."""
        ...


class SystemClock:
    """The clock of the computer."""

    def time(self) -> float:
        """Return the monotonic time, in seconds."""
        return time.monotonic()

    def sleep(self, seconds: float) -> None:
        """Wait a number of seconds."""
        time.sleep(seconds)


def _read_report(device: Device) -> str | None:
    try:
        return device.report()
    except OSError:
        # The device restarts, or the network is not ready yet.
        return None


def install_and_validate(
    device: Device,
    image_path: Path,
    version: str,
    *,
    clock: Clock | None = None,
    show: Callable[[str], None] = print,
) -> str:
    """Install an image, then wait for the validation of its version.

    Args:
        device: Client of the device.
        image_path: The OTA image.
        version: The version of the image.
        clock: The clock of the waits. `None` gives the clock of the
            computer.
        show: Function that shows a progress line.

    Returns:
        The last report of the device.

    Raises:
        ReleaseTestError: If the device refuses the image, does not
            validate the version in time, or goes back to another
            version.
    """
    if clock is None:
        clock = SystemClock()
    show(device.install(image_path.read_bytes()).strip())
    deadline = clock.time() + VALIDATION_LIMIT_SECONDS
    report = None
    while clock.time() < deadline:
        clock.sleep(POLL_INTERVAL_SECONDS)
        report = _read_report(device)
        if report is None:
            continue
        if (
            running_version(report) == version
            and running_ota_state(report) == VALID_STATE
        ):
            break
    else:
        raise ReleaseTestError(
            f"The device did not validate {version!r} in "
            f"{VALIDATION_LIMIT_SECONDS} s. Read GET / of the device."
        )
    show(f"The device validated {version}.")
    for _ in range(CONFIRMATION_CHECKS):
        clock.sleep(CONFIRMATION_INTERVAL_SECONDS)
        next_report = _read_report(device)
        if next_report is None:
            continue
        report = next_report
        current_version = running_version(report)
        if current_version != version:
            raise ReleaseTestError(
                f"The device runs {current_version!r} again, not "
                f"{version!r}. The server can have a target version for "
                "this device: in marbre, give it a moving track, or no "
                "target."
            )
    return report
