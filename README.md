# minicube

Personal firmware for the GeekMagic Cube-Max, a small desk display with an ESP32.

GeekMagic publishes only binaries of its firmware ([GeekMagicClock/Cube-Max](https://github.com/GeekMagicClock/Cube-Max)). This project decompiles the official firmware V3.3.45EN to find the hardware facts and the protocols. Then it gives a new firmware in Rust, with `esp-idf-svc`.

## Status

1. Done: study of the official firmware, without the device. The results are in [docs/](docs/):
   - [hardware.md](docs/hardware.md): pins, display, backlight, touch pad.
   - [monitor-protocol.md](docs/monitor-protocol.md): protocol of the Monitor application (AIDA64).
2. Next: read the full flash of the device (partition table, web pages, configuration).
3. Next: a first Rust firmware that shows text on the display.

## Folders

| Folder | Contents | In git |
|--------|----------|--------|
| `docs/` | Results of the study | yes |
| `tools/` | `minicube-tools`, the Python tools of the study | yes |
| `downloads.toml` | Files to download, with their SHA-256 | yes |
| `work/` | GeekMagic files, flash dumps, Ghidra projects, decompiled code | no |
| `.tools/` | Ghidra, Gradle, uv cache, ROM files, temporary files | no (except `.tools/tmp/.gitkeep`) |

Do not commit the files of `work/`:

- The GeekMagic files have no license.
- A flash dump contains the Wi-Fi password and the API keys of the device.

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

## Local files

Each tool of the project keeps its files in the repository:

- Ghidra keeps its settings, its cache and its temporary files in `.tools/ghidra-home/`.
- Gradle keeps its files in `.tools/gradle-home/`.
- uv keeps its cache in `.tools/uv-cache/` (variable `UV_CACHE_DIR` of `mise.toml`).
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
