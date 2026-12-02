import base64
import io
import json
import zipfile
from collections.abc import Sequence
from pathlib import Path

import pytest

from minicube_tools.download import sha256_of_file
from minicube_tools.release_test import (
    CANDIDATE_FILES,
    MANIFEST_NAME,
    Candidate,
    ReleaseTestError,
    check_candidate,
    find_candidate,
    install_and_validate,
    read_release_version,
    running_ota_state,
    running_version,
    save_candidate,
)


class FakeGh:
    """Gives a fixed output for each `gh api` path."""

    def __init__(self, outputs: dict[str, bytes]) -> None:
        """Keep the outputs of each path."""
        self.outputs = outputs
        self.calls: list[list[str]] = []

    def __call__(self, arguments: Sequence[str]) -> bytes:
        """Return the output of the path of the call."""
        self.calls.append(list(arguments))
        return self.outputs[arguments[-1]]


class FakeDevice:
    """Gives the reports of a list; None stands for no answer."""

    def __init__(self, reports: Sequence[str | None]) -> None:
        """Keep the reports, in order."""
        self.reports = list(reports)
        self.installed: list[bytes] = []

    def report(self) -> str:
        """Return the next report."""
        report = self.reports.pop(0)
        if report is None:
            raise OSError("no answer")
        return report

    def install(self, image: bytes) -> str:
        """Keep the image."""
        self.installed.append(image)
        return "Image written.\n"


class FakeClock:
    """A clock that moves only when the code waits."""

    def __init__(self) -> None:
        """Start at 0 s."""
        self.now = 0.0

    def sleep(self, seconds: float) -> None:
        """Move the clock."""
        self.now += seconds

    def time(self) -> float:
        """Return the time of the clock."""
        return self.now


def _artifact(
    name: str,
    created_at: str,
    *,
    branch: str = "release",
    expired: bool = False,
) -> dict[str, object]:
    return {
        "id": len(name) + len(created_at),
        "name": name,
        "created_at": created_at,
        "expired": expired,
        "workflow_run": {"id": 77, "head_branch": branch},
    }


def _report(version: str, state: str, partition: str = "app1") -> str:
    return (
        f"minicube {version}\nESP-IDF: v5.5.5\n"
        f"Running partition: {partition}\n"
        f"OTA state of the running partition: {state}\n"
    )


def _candidate_zip(names: Sequence[str]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        for name in names:
            archive.writestr(name, b"data")
    return buffer.getvalue()


ARTIFACT_MEMBERS = (
    "files/minicube.bin",
    "files/minicube.bin.sha256",
    "files/minicube.elf",
    "manifest.sha256",
)


def _write_candidate(folder: Path, image_bytes: bytes) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "minicube.bin").write_bytes(image_bytes)
    image_sha256 = sha256_of_file(folder / "minicube.bin")
    (folder / "minicube.bin.sha256").write_text(
        f"{image_sha256}  minicube.bin\n", encoding="utf-8"
    )
    (folder / "minicube.elf").write_bytes(b"elf")
    lines = [
        f"{sha256_of_file(folder / name)}  {name}" for name in CANDIDATE_FILES
    ]
    (folder / MANIFEST_NAME).write_text(
        "\n".join(lines) + "\n", encoding="utf-8"
    )
    return folder


def test_read_release_version_reads_version_of_the_release_branch() -> None:
    content = base64.b64encode(b"2026.12.1\n").decode("ascii")
    run = FakeGh(
        {
            "repos/owner/repo/contents/VERSION?ref=release": json.dumps(
                {"content": content}
            ).encode()
        }
    )

    assert read_release_version("owner/repo", run) == "2026.12.1"


def test_find_candidate_selects_the_newest_candidate_of_the_version() -> None:
    artifacts = [
        _artifact("release-files-2026.12.1-aaa", "2026-12-01T10:00:00Z"),
        _artifact("release-files-2026.12.1-bbb", "2026-12-02T10:00:00Z"),
        _artifact(
            "release-files-2026.12.1-ccc",
            "2026-12-03T10:00:00Z",
            expired=True,
        ),
        _artifact(
            "release-files-2026.12.1-ddd",
            "2026-12-04T10:00:00Z",
            branch="main",
        ),
        _artifact("release-files-2026.11.9-eee", "2026-12-05T10:00:00Z"),
    ]
    run = FakeGh(
        {
            "repos/owner/repo/actions/artifacts?per_page=100": json.dumps(
                [{"artifacts": artifacts[:3]}, {"artifacts": artifacts[3:]}]
            ).encode()
        }
    )

    candidate = find_candidate("owner/repo", "2026.12.1", run)

    assert candidate.name == "release-files-2026.12.1-bbb"
    assert candidate.run_id == 77


def test_find_candidate_refuses_a_version_with_no_candidate() -> None:
    run = FakeGh(
        {
            "repos/owner/repo/actions/artifacts?per_page=100": json.dumps(
                [{"artifacts": []}]
            ).encode()
        }
    )

    with pytest.raises(ReleaseTestError, match="No candidate"):
        find_candidate("owner/repo", "2026.12.1", run)


def test_save_candidate_extracts_the_files(tmp_path: Path) -> None:
    candidate = Candidate(
        name="release-files-2026.12.1-bbb",
        artifact_id=5,
        run_id=77,
        version="2026.12.1",
    )
    run = FakeGh(
        {
            "repos/owner/repo/actions/artifacts/5/zip": _candidate_zip(
                ARTIFACT_MEMBERS
            )
        }
    )

    folder = save_candidate("owner/repo", candidate, tmp_path, run)

    assert sorted(path.name for path in folder.iterdir()) == sorted(
        [*CANDIDATE_FILES, MANIFEST_NAME]
    )


def test_save_candidate_refuses_other_files(tmp_path: Path) -> None:
    candidate = Candidate(
        name="release-files-2026.12.1-bbb",
        artifact_id=5,
        run_id=77,
        version="2026.12.1",
    )
    run = FakeGh(
        {
            "repos/owner/repo/actions/artifacts/5/zip": _candidate_zip(
                [*ARTIFACT_MEMBERS, "../outside.txt"]
            )
        }
    )

    with pytest.raises(ReleaseTestError, match="has the files"):
        save_candidate("owner/repo", candidate, tmp_path, run)


def test_check_candidate_accepts_a_correct_image(
    tmp_path: Path, firmware_image_path: Path
) -> None:
    folder = _write_candidate(
        tmp_path / "candidate", firmware_image_path.read_bytes()
    )

    assert check_candidate(folder, "V9.9.9") == folder / "minicube.bin"


def test_check_candidate_refuses_another_version(
    tmp_path: Path, firmware_image_path: Path
) -> None:
    folder = _write_candidate(
        tmp_path / "candidate", firmware_image_path.read_bytes()
    )

    with pytest.raises(ReleaseTestError, match=r"'V9\.9\.9'"):
        check_candidate(folder, "2026.12.1")


def test_check_candidate_refuses_another_sha256(
    tmp_path: Path, firmware_image_path: Path
) -> None:
    folder = _write_candidate(
        tmp_path / "candidate", firmware_image_path.read_bytes()
    )
    (folder / "minicube.elf").write_bytes(b"changed")

    with pytest.raises(ReleaseTestError, match=r"manifest\.sha256"):
        check_candidate(folder, "V9.9.9")


def test_running_version_and_state_read_the_report() -> None:
    report = _report("2026.12.1", "pending verify")

    assert running_version(report) == "2026.12.1"
    assert running_ota_state(report) == "pending verify"


def test_install_and_validate_waits_for_the_valid_state(
    tmp_path: Path,
) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice(
        [
            _report("2026.12.1", "valid", "app0"),
            None,
            _report("2026.12.1", "valid", "app0"),
            _report("2026.12.1", "pending verify"),
            _report("2026.12.1", "valid"),
            _report("2026.12.1", "valid"),
            _report("2026.12.1", "valid"),
        ]
    )
    clock = FakeClock()

    report = install_and_validate(
        device,
        image_path,
        "2026.12.1",
        clock=clock,
        show=lambda line: None,
    )

    assert device.installed == [b"image"]
    assert running_version(report) == "2026.12.1"
    assert device.reports == []


def test_install_and_validate_refuses_a_version_that_goes_back(
    tmp_path: Path,
) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice(
        [
            _report("0.4.4", "valid", "app0"),
            _report("2026.12.1", "valid"),
            _report("0.4.4", "pending verify", "app0"),
        ]
    )
    clock = FakeClock()

    with pytest.raises(ReleaseTestError, match="moving track"):
        install_and_validate(
            device,
            image_path,
            "2026.12.1",
            clock=clock,
            show=lambda line: None,
        )


def test_install_and_validate_stops_after_the_limit(tmp_path: Path) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice(
        [_report("0.4.4", "valid", "app0")]
        + [_report("2026.12.1", "pending verify")] * 100
    )
    clock = FakeClock()

    with pytest.raises(ReleaseTestError, match="did not validate"):
        install_and_validate(
            device,
            image_path,
            "2026.12.1",
            clock=clock,
            show=lambda line: None,
        )


def test_install_and_validate_ignores_the_old_firmware_before_restart(
    tmp_path: Path,
) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice(
        [_report("2026.12.1", "valid", "app0")]
        + [_report("2026.12.1", "valid", "app0")] * 100
    )
    clock = FakeClock()

    with pytest.raises(ReleaseTestError, match="did not validate"):
        install_and_validate(
            device,
            image_path,
            "2026.12.1",
            clock=clock,
            show=lambda line: None,
        )


def test_install_and_validate_refuses_a_device_with_no_answer(
    tmp_path: Path,
) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice([None])

    with pytest.raises(ReleaseTestError, match="does not answer"):
        install_and_validate(
            device,
            image_path,
            "2026.12.1",
            clock=FakeClock(),
            show=lambda line: None,
        )
    assert device.installed == []


def test_install_and_validate_needs_answers_after_the_validation(
    tmp_path: Path,
) -> None:
    image_path = tmp_path / "minicube.bin"
    image_path.write_bytes(b"image")
    device = FakeDevice(
        [_report("0.4.4", "valid", "app0"), _report("2026.12.1", "valid")]
        + [None] * 100
    )

    with pytest.raises(ReleaseTestError, match="did not answer 2 times"):
        install_and_validate(
            device,
            image_path,
            "2026.12.1",
            clock=FakeClock(),
            show=lambda line: None,
        )
