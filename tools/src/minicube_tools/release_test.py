"""Test of the release candidate of minicube on the device.

The release pull request of GitHub builds a candidate: the artifact
`release-files-<version>-<key>`, with `minicube.bin`,
`minicube.bin.sha256` and `minicube.elf`. This module downloads the
newest candidate with the GitHub CLI (`gh`), checks it, installs it on
the device with `POST /ota`, and waits for the validation of the new
version. It does not merge and does not change the pull request.
"""

import base64
import http.client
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
    "MANIFEST_NAME",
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
    "running_partition",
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
# The artifact of release-files.yml of owpac/actions keeps the files in
# the folder files/, with the SHA-256 of each file in manifest.sha256.
ARTIFACT_FILES_FOLDER = "files/"
MANIFEST_NAME = "manifest.sha256"
APPLICATION_NAME = "minicube"
VALID_STATE = "valid"
OTA_STATE_PREFIX = "OTA state of the running partition: "
RUNNING_PARTITION_PREFIX = "Running partition: "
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
CONFIRMATION_LIMIT_SECONDS = 180
# A device that restarts can cut an answer.
READ_ERRORS = (OSError, http.client.HTTPException, ValueError)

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
    query = "per_page=100"
    if artifact_name is not None:
        query = f"name={artifact_name}&{query}"
    output = run(
        [
            "api",
            "--paginate",
            "--slurp",
            f"repos/{repository}/actions/artifacts?{query}",
        ]
    )
    pages = json.loads(output)
    artifacts = [artifact for page in pages for artifact in page["artifacts"]]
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
    expected_members = sorted(
        [f"{ARTIFACT_FILES_FOLDER}{name}" for name in CANDIDATE_FILES]
        + [MANIFEST_NAME]
    )
    with zipfile.ZipFile(archive_path) as archive:
        member_names = sorted(archive.namelist())
        if member_names != expected_members:
            raise ReleaseTestError(
                f"The candidate {candidate.name!r} has the files "
                f"{member_names!r}, not {expected_members!r}."
            )
        for name in CANDIDATE_FILES:
            contents = archive.read(f"{ARTIFACT_FILES_FOLDER}{name}")
            (candidate_folder / name).write_bytes(contents)
        (candidate_folder / MANIFEST_NAME).write_bytes(
            archive.read(MANIFEST_NAME)
        )
    archive_path.unlink()
    return candidate_folder


def _read_manifest(manifest_path: Path) -> dict[str, str]:
    manifest: dict[str, str] = {}
    for line in manifest_path.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        sha256, name = line.split(maxsplit=1)
        manifest[name.strip().lstrip("*")] = sha256.lower()
    return manifest


def check_candidate(candidate_folder: Path, version: str) -> Path:
    """Check the image of a candidate.

    Args:
        candidate_folder: Folder with the files of the candidate.
        version: The expected version.

    Returns:
        The path of `minicube.bin`.

    Raises:
        ReleaseTestError: If the SHA-256 of a file or the version of
            the image is not correct.
    """
    manifest = _read_manifest(candidate_folder / MANIFEST_NAME)
    for name in CANDIDATE_FILES:
        file_sha256 = sha256_of_file(candidate_folder / name)
        if manifest.get(name) != file_sha256:
            raise ReleaseTestError(
                f"{name!r} has the SHA-256 {file_sha256!r}, and "
                f"{MANIFEST_NAME} gives {manifest.get(name)!r}."
            )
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
            ReleaseTestError: If the device refuses the image, or does
                not answer.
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
        except READ_ERRORS as error:
            raise ReleaseTestError(
                f"The device {self.address!r} did not answer /ota: {error}"
            ) from error
        return body.decode("utf-8", "replace")


def running_version(report: str) -> str | None:
    """Return the version of the first line `minicube <version>`."""
    first_line = report.splitlines()[0] if report else ""
    name, _, version = first_line.partition(" ")
    if name != APPLICATION_NAME or not version:
        return None
    return version.strip()


def running_partition(report: str) -> str | None:
    """Return the running partition of a report, for example `app0`."""
    for line in report.splitlines():
        if line.startswith(RUNNING_PARTITION_PREFIX):
            return line.removeprefix(RUNNING_PARTITION_PREFIX).strip()
    return None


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
    except READ_ERRORS:
        # The device restarts, or the network is not ready yet.
        return None


def _is_new_valid_version(
    report: str, version: str, old_partition: str | None
) -> bool:
    # The new image runs from the other partition. Before its restart,
    # the old firmware can still answer with the same version.
    return (
        running_version(report) == version
        and running_ota_state(report) == VALID_STATE
        and running_partition(report) != old_partition
    )


def _wait_for_validation(
    device: Device, version: str, old_partition: str | None, clock: Clock
) -> str:
    deadline = clock.time() + VALIDATION_LIMIT_SECONDS
    while clock.time() < deadline:
        clock.sleep(POLL_INTERVAL_SECONDS)
        report = _read_report(device)
        if report is None:
            continue
        if _is_new_valid_version(report, version, old_partition):
            return report
    raise ReleaseTestError(
        f"The device did not validate {version!r} in "
        f"{VALIDATION_LIMIT_SECONDS} s. Read GET / of the device."
    )


def _confirm_version(
    device: Device, version: str, partition: str | None, clock: Clock
) -> str:
    deadline = clock.time() + CONFIRMATION_LIMIT_SECONDS
    confirmed_count = 0
    report = ""
    while confirmed_count < CONFIRMATION_CHECKS:
        if clock.time() >= deadline:
            raise ReleaseTestError(
                f"The device did not answer {CONFIRMATION_CHECKS} times "
                f"in {CONFIRMATION_LIMIT_SECONDS} s after the validation. "
                "Read GET / of the device."
            )
        clock.sleep(CONFIRMATION_INTERVAL_SECONDS)
        next_report = _read_report(device)
        if next_report is None:
            continue
        report = next_report
        current_version = running_version(report)
        if (
            current_version != version
            or running_partition(report) != partition
        ):
            raise ReleaseTestError(
                f"The device runs {current_version!r} again, not "
                f"{version!r}. The server can have a target version for "
                "this device: in marbre, give it a moving track, or no "
                "target."
            )
        confirmed_count += 1
    return report


def install_and_validate(
    device: Device,
    image_path: Path,
    version: str,
    *,
    clock: Clock | None = None,
    show: Callable[[str], None] = print,
) -> str:
    """Install an image, then wait for the validation of its version.

    The new version must run from the other application partition, in
    the OTA state `valid`. Then the function reads the version
    `CONFIRMATION_CHECKS` more times.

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
        ReleaseTestError: If the device does not answer, refuses the
            image, does not validate the version in time, or goes back
            to another version.
    """
    if clock is None:
        clock = SystemClock()
    report_before = _read_report(device)
    if report_before is None:
        raise ReleaseTestError(
            "The device does not answer GET /. Check its address."
        )
    old_partition = running_partition(report_before)
    show(device.install(image_path.read_bytes()).strip())
    report = _wait_for_validation(device, version, old_partition, clock)
    show(f"The device validated {version}.")
    return _confirm_version(device, version, running_partition(report), clock)
