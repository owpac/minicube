# minicube

Personal firmware for the GeekMagic Cube-Max, a small desk display with an ESP32.

GeekMagic publishes only binaries of its firmware ([GeekMagicClock/Cube-Max](https://github.com/GeekMagicClock/Cube-Max)). This project decompiles the official firmware V3.3.45EN to find the hardware facts and the protocols. Then it gives a new firmware in Rust, with `esp-idf-svc`.

## Status

1. Done: study of the official firmware, without the device. The results are in [docs/](docs/):
   - [hardware.md](docs/hardware.md): pins, display, backlight, touch pad.
   - [monitor-protocol.md](docs/monitor-protocol.md): protocol of the Monitor application (AIDA64).
2. Done: the [rescue firmware](#rescue-firmware), a small Rust firmware that reads the full flash of the device over Wi-Fi. On 2026-11-20, it read the full flash 2 times, then the rollback started the official firmware again.
3. Done: the [minicube firmware](#minicube-firmware), a first Rust firmware that shows text on the display. On 2026-11-20, the test on the device confirmed the display, the backlight and the touch pad.
4. Done: the [bench firmware](#bench-firmware) measured the limits of the device ([performance.md](docs/performance.md)): no PSRAM, 149 KiB of free RAM, a download speed of approximately 400 KiB/s, and the decode times of JPEG, PNG, GIF and MJPEG.
5. Next: select the path of the content server ([features.md](docs/features.md)). [performance.md](docs/performance.md) recommends still PNG images, as a TRMNL device.

## Folders

| Folder | Contents | In git |
|--------|----------|--------|
| `docs/` | Results of the study | yes |
| `tools/` | `minicube-tools`, the Python tools of the study | yes |
| `firmware/` | Rust workspace of the firmware: `minicube`, `rescue`, `bench`, and their shared library `device` | yes |
| `downloads.toml` | Files to download, with their SHA-256 | yes |
| `work/` | GeekMagic files, flash dumps, Ghidra projects, decompiled code, firmware build output | no |
| `.tools/` | Ghidra, Gradle, Rust, ESP-IDF, caches, ROM files, temporary files | no (except `.tools/tmp/.gitkeep`) |

Do not commit the files of `work/`:

- The GeekMagic files have no license.
- A flash dump contains the Wi-Fi password and the API keys of the device.
- The build output of the firmware contains the Wi-Fi password of the device.

## Installation

The project needs [mise](https://mise.jdx.dev/) and [uv](https://docs.astral.sh/uv/). mise installs Java 25 (for Ghidra) and Python 3.14.

```sh
mise trust
mise install
mise exec -- uv run --project tools minicube-tools fetch
```

`ghidra install` extracts Ghidra 12.2 into `.tools/`. Ghidra 12.2 has no native decompiler for macOS. Thus the command builds it with Gradle (approximately 5 minutes).

## Use

Run each command in the root folder of the repository:

```sh
# Contents of an application image
mise exec -- uv run --project tools minicube-tools info work/vendor/FW_Cube-Max_V3.3.45EN.bin

```

## Rescue firmware

The rescue firmware is a small Rust application (`firmware/rescue/`, `esp-idf-svc`). You install it with the page `/update` of the official firmware. It gives an HTTP server to read the full flash, and to go back to the official firmware.

The [minicube firmware](#minicube-firmware) uses the same toolchain, the same build command and the same safety rules. The 2 firmwares share the library `firmware/device/` (Wi-Fi, HTTP server, OTA, report, flash endpoints) and the ESP-IDF configuration `firmware/sdkconfig.defaults`.

### Rust toolchain

The Rust tools are for macOS on Apple silicon. `downloads.toml` gives the version and the SHA-256 of each downloaded binary.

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

Copy `/.sys/config.json` from the device to `work/device/http/.sys/config.json` first. The build reads the Wi-Fi name (key `a`) and the Wi-Fi password (key `p`) from this file, and puts them in the firmware.

```sh
mise exec -- uv run --project tools minicube-tools firmware build minicube-rescue
mise exec -- uv run --project tools minicube-tools info work/firmware/minicube-rescue.bin
```

`firmware build` takes the name of a package: `minicube-rescue`, `minicube` or `minicube-bench`. The OTA image is `work/firmware/<package>.bin`. The build output (`work/firmware/target/`) and the image contain the Wi-Fi password: do not publish them.

`info` shows the same project name (`libespidf`) and the same version for all the packages. Use the SHA-256 to identify an image.

To run another cargo command, use `rust run`. It runs the command in `firmware/`, with the Rust environment:

```sh
mise exec -- uv run --project tools minicube-tools rust run -- cargo fmt --check
mise exec -- uv run --project tools minicube-tools rust run -- cargo clippy --release --workspace -- -D warnings
```

### Behavior

1. The firmware writes its log to UART0 (115200 baud).
2. It connects to the Wi-Fi network of the build.
3. If it does not connect in 30 s, it starts the access point `minicube-rescue` (WPA2, password `minicube-rescue`). Its address is then `http://192.168.4.1/`.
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
curl -X POST --data-binary @work/vendor/FW_Cube-Max_V3.3.45EN.bin 'http://<address>/ota?confirm=yes'
```

### Safety

- The firmware does not initialize, erase or write the NVS partition. The Wi-Fi driver keeps its settings in RAM.
- The firmware writes the flash only in 2 endpoints. `/boot-official` writes the OTA data partition. `/ota` writes the other application partition and the OTA data partition.
- `/ota` replaces the official firmware in the other partition. The new application starts in the OTA state "undefined": the bootloader does not roll it back.
- If `/ota` stops before the end, the other partition has no correct application, and the boot partition does not change. Send the image again.
- The firmware does not mark itself as valid, so it stays in the OTA state "pending verify". The bootloader has the rollback option (confirmed on the device on 2026-11-20). Thus a restart or a power cycle starts the official firmware again, and `/reboot` also goes back to the official firmware.
- The HTTP server has no authentication, and `/flash` gives the Wi-Fi password of the device. Use the firmware only on a network that you trust.

## minicube firmware

The minicube firmware (`firmware/minicube/`) is the first version of the new firmware. It starts the display, the backlight and the touch pad, and shows their state. Its purpose is to confirm the hardware facts of [docs/hardware.md](docs/hardware.md) on the device.

```sh
mise exec -- uv run --project tools minicube-tools firmware build minicube
mise exec -- uv run --project tools minicube-tools info work/firmware/minicube.bin
```

Install `work/firmware/minicube.bin` with the page `/update` of the official firmware, as the rescue firmware.

### Screen

The screen shows this text, and updates the changed lines 4 times each second:

- The title `minicube` in yellow, then the firmware version.
- The Wi-Fi state (`Wi-Fi station`, `AP minicube-rescue` or `Wi-Fi not connected`) and the IP address.
- The raw value of the touch pad and its baseline.
- `Touched yes` or `Touched no`, and the number of touches.
- The backlight level and its polarity.
- The mirror and the color inversion of the display.
- 3 rectangles with the letters `R`, `G` and `B`. The correct colors are red, green and blue, on a black background.

Do not touch the top of the case during the first seconds after the Wi-Fi connection. The firmware then reads the baseline of the touch pad. A touch is a filtered value that is less than 80 % of the baseline.

### Endpoints

The firmware has all the [endpoints of the rescue firmware](#behavior). `GET /` also gives the state of the display, the backlight, the touch pad and the Wi-Fi connection. If one of these parts does not start, `GET /` gives the error, and the HTTP server continues.

| Endpoint | Result |
|----------|--------|
| `POST /backlight?confirm=yes&level=<0-255>&inverted=<0\|1>` | Sets the brightness (0 is off, 255 is the maximum) and the polarity of the PWM. `inverted` is optional |
| `POST /display?confirm=yes&mirror=<0\|1>&invert=<0\|1>` | Sets the horizontal mirror and the color inversion, then draws the screen again. The 2 parameters are optional |

The settings stay until the device restarts. The default values are constants in `firmware/minicube/src/backlight.rs` and `firmware/minicube/src/screen.rs`.

### Backlight polarity

The default is the level 255 with an inverted polarity (the backlight is on when the GPIO is low). The test on the device of 2026-11-20 confirmed this polarity. To do the test again, set a low level, then a high level:

```sh
curl -X POST 'http://<address>/backlight?confirm=yes&level=20&inverted=1'
curl -X POST 'http://<address>/backlight?confirm=yes&level=240&inverted=1'
```

- If the screen is dark at the level 20 and bright at the level 240, the polarity is inverted.
- If the screen is bright at the level 20 and dark at the level 240, the polarity is normal. Use `inverted=0`.

### Display settings

The defaults are the horizontal mirror on, the color inversion off and the RGB order. The test on the device of 2026-11-20 confirmed them. If the text is mirrored, or if the colors of the 3 rectangles are not correct, change the settings:

```sh
curl -X POST 'http://<address>/display?confirm=yes&mirror=0'
curl -X POST 'http://<address>/display?confirm=yes&invert=0'
```

If red and blue are exchanged with the 2 values of `invert`, the color order is not correct. Change the constant `COLOR_ORDER` in `screen.rs`, then build the image again.

### Return to the official firmware

- `curl -X POST 'http://<address>/reboot?confirm=yes'`, or a power cycle: the bootloader rolls back to the official firmware.
- `curl -X POST 'http://<address>/boot-official?confirm=yes'` selects the partition of the official firmware, then restarts.

The firmware obeys the [safety rules](#safety) of the rescue firmware. A panic or a fatal error also restarts the device, thus the official firmware starts again.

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

- Ghidra keeps its settings, its cache and its temporary files in `.tools/ghidra-home/`.
- Gradle keeps its files in `.tools/gradle-home/`.
- uv keeps its cache in `.tools/uv-cache/` (variable `UV_CACHE_DIR` of `mise.toml`).
- rustup and cargo keep their files in `.tools/rustup/` and `.tools/cargo/`. ESP-IDF keeps its files in `.tools/espressif/`, and pip keeps its cache in `.tools/pip-cache/`.
- A tool that writes in the home folder writes in `.tools/home/` (variable `HOME` of the Rust commands).
- cargo writes the build output of the firmware in `work/firmware/target/`. The bench firmware has its own ESP-IDF settings, thus its build output goes to `work/firmware/target-minicube-bench/`.
- The temporary files go to `.tools/tmp/` (variable `TMPDIR` of `mise.toml`).

To remove all the local files, remove `.tools/` and `work/`, then run `mise prune` to remove Java 25 if no other project uses it.

## Development

```sh
cd tools
mise exec -- uv run ruff format src tests
mise exec -- uv run ruff check src tests
mise exec -- uv run mypy src tests
mise exec -- uv run pytest
```
