# minicube

minicube is a firmware in Rust (`esp-idf-svc`) for a small ESP32 display of 240 x 240 pixels. It gets its images from a server with the [TRMNL protocol](docs/trmnl-protocol.md) (BYOS):

- PNG images, from each TRMNL server.
- GIF animations, firmware updates (OTA) and the backlight setting of the device page, with the extensions of the server marbre.
- A clock screen. The device also shows it when the server does not answer.

The device keeps its Wi-Fi network and its server in its NVS: the firmware image has no secret. A new device opens an access point for its setup.

## Supported hardware

The firmware needs these parts:

- An ESP32 (classic, Xtensa LX6). A PSRAM is not necessary.
- A flash of 8 MB, with this partition table: 2 application partitions of 2.125 MB (`app0` and `app1`), and LittleFS (`spiffs`). The bootloader has the rollback option.
- A display ST7789 of 240 x 240 pixels on SPI, a backlight on GPIO 25 (inverted PWM), and a touch pad on GPIO 32.

The tested device is the GeekMagic Cube-Max (ESP32-D0WD, no PSRAM). Another device with the same parts, the same pins and the same partition table can work, but it has no test. Other GeekMagic models, for example the SmallTV Pro, have other pins or another flash.

[hardware.md](docs/hardware.md) gives the pins and the partitions. [minicube-firmware.md](docs/minicube-firmware.md) gives the first installation from the official firmware of the Cube-Max.

## Status

1. Done: the hardware facts and the protocol of the Monitor application, in [docs/](docs/):
   - [hardware.md](docs/hardware.md): pins, display, backlight, touch pad.
   - [monitor-protocol.md](docs/monitor-protocol.md): protocol of the Monitor application (AIDA64).
   - [trmnl-protocol.md](docs/trmnl-protocol.md): the TRMNL protocol and its extensions, as minicube uses them.
2. Done: the [rescue firmware](#rescue-firmware), a small Rust firmware that reads the full flash of the device over Wi-Fi. On 2026-11-20, it read the full flash 2 times, then the rollback started the official firmware again.
3. Done: a first minicube firmware that shows text on the display. On 2026-11-20, the test on the device confirmed the display, the backlight and the touch pad.
4. Done: the [bench firmware](#bench-firmware) measured the limits of the device ([performance.md](docs/performance.md)): no PSRAM, 149 KiB of free RAM, a download speed of approximately 400 KiB/s, and the decode times of JPEG, PNG, GIF and MJPEG.
5. Done: the owner selected path A: still PNG images from a larapaper server, as a TRMNL device ([trmnl-protocol.md](docs/trmnl-protocol.md)).
6. Done: the [minicube firmware](#minicube-firmware) 0.2.1, a TRMNL client of larapaper with a clock screen ([minicube-firmware.md](docs/minicube-firmware.md)). On 2026-11-20, it became the permanent firmware of the device.
7. Done: the server marbre replaces larapaper (separate repository `owpac/marbre`).
8. Done: the minicube firmware (versions 0.3.0 to 0.4.4) plays the GIF files of marbre from a cache in LittleFS, and installs the firmware updates of marbre. Its image has no Wi-Fi network and no server. Since 2026-11-22, the device has no official firmware: the 2 application partitions hold minicube.
9. Done: a CI builds the firmware, and the [releases](#releases) publish it for marbre.
10. Next: the Monitor screen (AIDA64) and a device token.

## Folders

| Folder | Contents | In git |
|--------|----------|--------|
| `docs/` | Hardware facts, protocols, behavior and measures of the firmware | yes |
| `tools/` | `minicube-tools`, the Python tools of the firmware: downloads, Rust toolchain, build, contents of an image | yes |
| `firmware/` | Rust workspace of the firmware: `minicube`, `rescue`, `bench`, their shared library `device`, and `logic` (code of minicube without ESP-IDF, with tests on the computer) | yes |
| `downloads.toml` | Files to download, with their SHA-256 | yes |
| `.github/` | The CI, the release workflows, the build action of the releases, Dependabot | yes |
| `VERSION`, `CHANGELOG.md` | The last release and its changes ([Releases](#releases)) | yes |
| `work/` | Flash dumps, copies of device files, firmware build output | no |
| `.tools/` | Rust, ESP-IDF, caches, temporary files | no (except `.tools/tmp/.gitkeep`) |

Do not commit the files of `work/`:

- A flash dump contains the Wi-Fi password and the API keys of the device.
- The build output of the firmware contains the Wi-Fi password of the device.

## Installation

The project needs [mise](https://mise.jdx.dev/) and [uv](https://docs.astral.sh/uv/). mise installs Python 3.14.

```sh
mise trust
mise install
```

The section [Rust toolchain](#rust-toolchain) installs the tools of the firmware.

## Rescue firmware

The rescue firmware is a small Rust application (`firmware/rescue/`, `esp-idf-svc`). You install it with the page `/update` of the official firmware. It gives an HTTP server to read the full flash, and to go back to the official firmware.

Since 2026-11-22, the device has no official firmware. Install the rescue and bench firmwares with `/ota` of minicube: they stay "pending verify", thus a restart starts minicube again. A later change removes these 2 firmwares.

The [minicube firmware](#minicube-firmware) and the [bench firmware](#bench-firmware) use the same toolchain and the same build command. The 3 firmwares share the library `firmware/device/` (Wi-Fi, HTTP server, OTA, report, flash endpoints, PNG decoder) and the ESP-IDF configuration `firmware/sdkconfig.defaults`. The rescue and bench firmwares obey the [safety rules](#safety) of this section. The minicube firmware has its own rules: it writes its NVS namespace and marks itself as valid ([minicube-firmware.md](docs/minicube-firmware.md)).

### Rust toolchain

The Rust tools are for macOS on Apple silicon, and for Linux x86_64 (the runners of the CI). `downloads.toml` gives the version and the SHA-256 of each downloaded binary. On Linux, fetch the groups `rustup-linux espup-linux ldproxy-linux`.

```sh
mise exec -- uv run --project tools minicube-tools fetch rustup espup ldproxy
mise exec -- uv run --project tools minicube-tools rust install
```

`rust install` installs these tools in `.tools/` (approximately 1 GB):

- rustup 1.29.3, with `RUSTUP_HOME=.tools/rustup` and `CARGO_HOME=.tools/cargo`.
- The Rust toolchain `esp` 1.100.0.0 for Xtensa and its LLVM, with espup 0.19.0.
- ldproxy 0.3.2.

The first build downloads ESP-IDF v5.5.5 and its tools into `.tools/espressif/` (approximately 4.3 GB, 10 minutes). You can remove `.tools/espressif/dist/` (0.5 GB of downloaded archives) after the first build. The file `firmware/.cargo/config.toml` gives the ESP-IDF version. The file `firmware/Cargo.lock` gives the version of each crate (`esp-idf-svc` 0.53.0).

Each Rust command runs with `HOME=.tools/home`. Thus rustup, espup, cargo and ESP-IDF write nothing in your home folder. They do not use the Rust that is installed on the computer.

### Build

The rescue and bench firmwares have no settings in the NVS: their build puts the Wi-Fi network of the device in the image. Copy `/.sys/config.json` from the device to `work/device/http/.sys/config.json` first. The build reads the Wi-Fi name (key `a`) and the Wi-Fi password (key `p`) from this file. The image of the minicube firmware never contains the Wi-Fi network: the device keeps it in its NVS.

```sh
mise exec -- uv run --project tools minicube-tools firmware build minicube-rescue
mise exec -- uv run --project tools minicube-tools info work/firmware/minicube-rescue.bin
```

`firmware build` takes the name of a package: `minicube-rescue`, `minicube` or `minicube-bench`. The OTA image is `work/firmware/<package>.bin`. The build output (`work/firmware/target/`) and the images of the rescue and bench firmwares contain the Wi-Fi password: do not publish them.

`info` shows the same project name (`libespidf`) and the same version for all the packages. Use the SHA-256 to identify an image.

To run another cargo command, use `rust run`. It runs the command in `firmware/`, with the Rust environment:

```sh
mise exec -- uv run --project tools minicube-tools rust run -- cargo fmt --check
mise exec -- uv run --project tools minicube-tools rust run -- cargo clippy --release --workspace -- -D warnings
```

`rust run` uses the shared target folder and the shared ESP-IDF settings. The minicube package needs its own settings and its LittleFS component: `cargo clippy` of `rust run` does not compile it. Use `firmware build minicube` to check it.

### Behavior

1. The firmware writes its log to UART0 (115200 baud).
2. It connects to the Wi-Fi network of the build.
3. If it does not connect in 30 s, it starts the access point `minicube-rescue` (WPA2, password `minicube-rescue`). Its address is then `http://192.168.71.1/` (default of `esp-idf-svc`).
4. It starts an HTTP server on port 80.

| Endpoint | Result |
|----------|--------|
| `GET /` | Text report: versions, chip, MAC address, flash size, running partition, boot partition, OTA state, flash encryption, secure boot, partitions, application descriptions, free heap |
| `GET /partitions.bin` | The raw partition table: `0xC00` bytes at the flash offset `0x8000` |
| `GET /flash` | The full flash, with a `Content-Length` header. The parameters `offset` and `length` select a part (decimal, or hexadecimal with `0x`) |
| `POST /boot-official?confirm=yes` | Selects the other application partition as the boot partition, then restarts |
| `POST /ota?confirm=yes` | Writes the request body (an application image) to the other application partition, selects it as the boot partition, then restarts |
| `POST /reboot?confirm=yes` | Restarts |

Without `confirm=yes`, a `POST` endpoint answers 400 and does nothing.

```sh
curl http://<address>/
curl -o work/device/flash.bin http://<address>/flash
curl -X POST 'http://<address>/boot-official?confirm=yes'
curl -X POST --data-binary @work/firmware/minicube.bin 'http://<address>/ota?confirm=yes'
```

### Safety

- The firmware does not initialize, erase or write the NVS partition. The Wi-Fi driver keeps its settings in RAM.
- The firmware writes the flash only in 2 endpoints. `/boot-official` writes the OTA data partition. `/ota` writes the other application partition and the OTA data partition.
- `/ota` replaces the official firmware in the other partition. The new application starts in the OTA state "undefined": the bootloader does not roll it back.
- If `/ota` stops before the end, the other partition has no correct application, and the boot partition does not change. Send the image again.
- The firmware does not mark itself as valid, so it stays in the OTA state "pending verify". The bootloader has the rollback option (confirmed on the device on 2026-11-20). Thus a restart or a power cycle starts the official firmware again, and `/reboot` also goes back to the official firmware.
- The HTTP server has no authentication, and `/flash` gives the Wi-Fi password of the device. Use the firmware only on a network that you trust.

## minicube firmware

The minicube firmware (`firmware/minicube/`) is the permanent firmware of the device. `VERSION` gives its last release. It gets 240 x 240 PNG images and GIF files from marbre with the TRMNL BYOS protocol and the extensions of marbre (HTTPS), it installs the firmware updates of marbre, and it shows a clock. [minicube-firmware.md](docs/minicube-firmware.md) gives the behavior, the settings, the endpoints, the validation, the updates, the safe mode and the tests on the device.

```sh
mise exec -- uv run --project tools minicube-tools rust run -- cargo test -p minicube-logic --target aarch64-apple-darwin
mise exec -- uv run --project tools minicube-tools firmware build minicube
curl -sS -X POST --data-binary @work/firmware/minicube.bin -w '%{http_code}\n' 'http://<address>/ota?confirm=yes'
```

The image is general: it has no Wi-Fi network and no server. A new device opens the access point `minicube-setup`: its page `/setup` receives the Wi-Fi network and the URL of the server. An update keeps the settings of the NVS.

Important points:

- After an installation, the firmware is "pending verify": a restart or a power cut starts the previous firmware. The next versions validate themselves after 2 min, with a correct cycle and an image on the display. If a version is not valid after 15 min, it goes back to the previous version.
- After 3 abnormal restarts in a row, the firmware starts in a safe mode with only Wi-Fi (network of the NVS, then the access point `minicube-rescue`), `/ota`, `/reboot` and `/boot-official`.
- The normal method of update is marbre: the user selects a version on the device page. The other method is `/ota` of minicube.
- The endpoints have no token yet. Use the firmware only on a network that you trust.

## Bench firmware

The bench firmware (`firmware/bench/`) is a test firmware. It measures the PSRAM, the free RAM, the download speed over Wi-Fi, and the time to decode and show JPEG, PNG, GIF and MJPEG images. [performance.md](docs/performance.md) gives the method and the results.

The firmware has the endpoints of the rescue firmware and the same [safety rules](#safety). Only the bench has these ESP-IDF settings (`firmware/bench/sdkconfig.defaults`): it looks for a PSRAM at startup, and the CPU runs at 240 MHz.

```sh
firmware/bench/make-test-files.sh
mise exec -- uv run --project tools minicube-tools firmware build minicube-bench
python3 -m http.server 8000 --bind <computer address> --directory work/bench
```

The script makes the test files in `work/bench/`. The HTTP server gives these files to the device. Serve only `work/bench/`: `work/` also contains the Wi-Fi password. Install `work/firmware/minicube-bench.bin` with the page `/update` of the official firmware.

Each test is a `GET` endpoint that gives its results as text. `<url>` is the URL of a test file on the computer, without `&`.

| Endpoint | Test |
|----------|------|
| `GET /` | Report of the rescue firmware, then CPU frequency, chip package, PSRAM, free RAM and Wi-Fi state |
| `GET /bench/display?count=<1-200>` | Full frames from RAM to the display |
| `GET /bench/download?url=<url>&count=<1-20>&read=<512-32768>&keep=<0\|1>` | Download speed |
| `GET /bench/jpeg?url=<url>&count=<1-50>` | JPEG decode (ROM decoder), with and without the display |
| `GET /bench/png?url=<url>&source=<memory\|stream>&count=<1-50>` | PNG decode, from RAM or during the download |
| `GET /bench/gif?url=<url>&source=<memory\|stream>&loops=<1-10>` | GIF frames for each second |
| `GET /bench/mjpeg?url=<url>&source=<memory\|stream>&loops=<1-10>` | MJPEG frames for each second |
| `POST /wifi?confirm=yes&power-save=<none\|min\|max>` | Sets the power save mode of Wi-Fi |

Each test checks the free RAM first. If the RAM is not sufficient, the test answers 500. The HTTP server answers one request at a time: during a test, the other requests wait. If a test does not complete in 240 s, the endpoint answers 504, and the test continues. A new test during this time answers 503.

## Local files

Each tool of the project keeps its files in the repository:

- uv keeps its cache in `.tools/uv-cache/` (variable `UV_CACHE_DIR` of `mise.toml`).
- rustup and cargo keep their files in `.tools/rustup/` and `.tools/cargo/`. ESP-IDF keeps its files in `.tools/espressif/`, and pip keeps its cache in `.tools/pip-cache/`.
- A tool that writes in the home folder writes in `.tools/home/` (variable `HOME` of the Rust commands).
- cargo writes the build output of the firmware in `work/firmware/target/`. The minicube and bench firmwares have their own ESP-IDF settings, thus their build output goes to `work/firmware/target-minicube/` and `work/firmware/target-minicube-bench/`.
- The temporary files go to `.tools/tmp/` (variable `TMPDIR` of `mise.toml`).

To remove all the local files, remove `.tools/` and `work/`, then run `mise prune` to remove Python 3.14 if no other project uses it.

## Releases

The version of minicube is `YYYY.M.N`: the year, the month, and a number in the month. The workflows of [owpac/actions](https://github.com/owpac/actions) make the releases (`.github/workflows/release*.yml`):

1. After each push to `main`, the workflow `release-pr` opens or updates the pull request "chore: release YYYY.M.N". It writes the version in `VERSION`, `firmware/minicube/Cargo.toml`, `firmware/Cargo.lock` and `firmware/minicube/sdkconfig.defaults`, and all of `CHANGELOG.md` from the commit messages.
2. The pull request is a draft. Its workflow `release` builds the candidate: `minicube.bin`, `minicube.bin.sha256` and `minicube.elf`. A commit that changes only the documentation keeps the candidate. A new candidate converts the pull request to a draft again.
3. A person tests the candidate on the device (see below), then marks the pull request as ready: `gh pr ready release`.
4. The workflow `release-merge` merges the pull request at 19:00 UTC. To merge at once, run `gh workflow run release-merge.yml`.
5. The merge starts the workflow `release` on `main`. It tags the commit and publishes a GitHub release with the same 3 files, with no new build.
6. marbre reads the releases of this repository, and downloads `minicube.bin`. The device installs it when its track in marbre gives this version.

Test the candidate of the release pull request:

1. In marbre, give the device a moving track (stable by default), or no target version. If not, marbre installs another version during the test.
2. Run the test command. It downloads the newest candidate with `gh`, and checks its SHA-256 and its version. Then it asks a question, installs the image with `/ota`, and waits for the validation (approximately 2 min):

   ```sh
   mise exec -- uv run --project tools minicube-tools release test <address>
   ```

3. Look at the display during the test: an image of the server, then the GIF files.
4. If the device works, run `gh pr ready release`.

Merge the release pull request with `release-merge`, not with the button of GitHub. A merge with the button or with `gh pr merge` gives the name of your GitHub profile to the commit.

Download a version:

- `https://github.com/owpac/minicube/releases/download/<version>/minicube.bin`
- the last version: `https://github.com/owpac/minicube/releases/latest/download/minicube.bin`

The image also contains its version. `minicube.bin.sha256` gives its SHA-256.

The repository needs the GitHub App of the releases, with the variable `RELEASE_APP_CLIENT_ID` and the secret `RELEASE_APP_PRIVATE_KEY` (section "Prepare the project" of the README of owpac/actions). If a release does not complete, read the section "Recover a failed release" of this README. The App must have the permission Workflows (read and write): the workflow `release` pushes the tag with a token of the App.

## Development

```sh
cd tools
mise exec -- uv run ruff format src tests
mise exec -- uv run ruff check src tests
mise exec -- uv run mypy src tests
mise exec -- uv run pytest
```

The CI (`.github/workflows/ci.yml`) runs these checks, `cargo fmt`, the tests of `minicube-logic` and the build of the firmware. It runs in each pull request: the ruleset of `main` requires its 3 jobs. On `main`, it runs after each push that changes a file of the build.

Dependabot opens one pull request each week for each group: the crates, the Python packages, the actions of owpac and the other GitHub actions. If a pull request of Dependabot fixes a security advisory with a new patch or minor version, the workflow `dependabot-merge` enables its auto-merge. GitHub then merges the pull request after the required checks. The repository needs the settings Allow auto-merge and Dependabot security updates.

The commit messages obey [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `refactor:`, `perf:`, `test:`, `build:`, `ci:` or `chore:`, with a scope if it helps (`feat(minicube):`). A `!` after the type marks a breaking change (`feat(minicube)!:`). The changelog of each release comes from these messages.

## License

minicube is free software under the GNU General Public License, version 3 or later (`GPL-3.0-or-later`). [LICENSE](LICENSE) gives the text of the license.
