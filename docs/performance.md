# Performance of the Cube-Max

This file gives the limits of the device that the content server needs: PSRAM, free RAM, download speed over Wi-Fi, and the time to decode and show an image or an animation. The bench firmware (`firmware/bench/`) did the measures on the device on 2026-11-20.

The measures help to select one of the 2 paths of the content server (see [features.md](features.md), section "New features"):

- **Path A**: a TRMNL client and a larapaper server. The device gets one still image (PNG) at a fixed interval.
- **Path B**: a minicube protocol. The device also gets animations: GIF files and MJPEG video.

## Recommendation

**Path A.** The device has no PSRAM, and the 3 thresholds of path B do not pass. The 2 thresholds of path A pass with a large margin.

| Id | Condition | Measure | Result |
|----|-----------|---------|--------|
| A1 | The download of a 240 x 240 PNG image of 120 KB takes less than 2 s. | 118 KB photo: 361 ms of network wait, 587 ms in total with the decode and the display (median of 7). One run of 7 took 2.2 s. | pass |
| A2 | The decode and the display of a 240 x 240 PNG image take less than 1 s. | Dashboard: 81 ms. Photo: 222 ms or less. | pass |
| B1 | A 240 x 240 GIF with full photo frames plays at 10 frames/s or more (decode and display, file in RAM). | Not measurable: the 2.2 MB file cannot stay in RAM. Estimate from the stream test: without the network wait, 111 ms for each frame (9.0 frames/s). | fail (estimate) |
| B2 | A 240 x 240 MJPEG stream plays at 15 frames/s or more over Wi-Fi, end to end. | 5.9 frames/s (6.2 without Wi-Fi power save). From RAM: 10.0 frames/s. | fail |
| B3 | The device keeps a GIF of 2 MB in RAM, or plays it from the stream at 10 frames/s or more. | Largest free block: 108 KiB. From the stream: 4.4 frames/s. | fail |

The thresholds and the decision rule were written before the measures:

- If B1, B2 and B3 pass, the recommendation is B. Path B also shows the still images of path A.
- If one of B1, B2 or B3 does not pass, the recommendation is A.

B1 is an estimate near the threshold, but the result does not depend on it: B2 and B3 do not pass, with a large difference. A faster network also cannot change the result. From RAM, without the network, MJPEG plays at 10.0 frames/s only (B2), and a 2 MB GIF cannot stay in RAM (B3).

The minicube firmware 0.2.0 confirmed path A with HTTPS on the device: during the download and the decode of an image, the smallest free internal RAM was 51.1 KiB ([minicube-firmware.md](minicube-firmware.md#measurements-on-the-device)).

Small animations with flat colors are possible: a 240 x 240 GIF of this type plays at 18.0 frames/s from RAM and at 13.5 frames/s from the stream. Thus a later version of path A can add short flat animations. The decision rule does not use this result.

Since version 0.3.0 (2026-11-22), the minicube firmware keeps the GIF files of marbre in LittleFS, and plays them from the flash, without the network (see [GIF from the flash](#gif-from-the-flash)).

## Results

### Chip and memory

| Fact | Value |
|------|-------|
| Chip | ESP32-D0WD (eFuse package code 1), revision v3.1, 2 cores |
| PSRAM in the package | no (chip feature "embedded PSRAM": false) |
| External PSRAM | not found. The bench firmware looks for a PSRAM at startup (`CONFIG_SPIRAM`, `CONFIG_SPIRAM_IGNORE_NOTFOUND`). The 2 installs gave the same result. |
| CPU frequency of the bench | 240 MHz |
| Internal RAM, total | 284.9 KiB |
| Internal RAM, free after the start of Wi-Fi and of the HTTP server | 149.3 KiB |
| Largest free block | 108.0 KiB |

The official firmware calls `psramInit` (Arduino-ESP32), but the device has no PSRAM. Without PSRAM, a file or a buffer must be less than 108 KiB. Also, a test keeps 48 KiB free for Wi-Fi and lwIP.

### Display

The bench sends full frames from RAM to the display, with the path of the minicube firmware: mipidsi 0.10, SPI at 40 MHz, transfers of 4096 bytes, strips of 240 x 16 pixels.

| Measure | Value |
|---------|-------|
| Time for each frame (30 frames) | 40.7 ms (24.6 frames/s) |
| SPI floor (240 x 240 x 16 bits at 40 MHz) | 23.0 ms |

The difference of 17.7 ms is the time of mipidsi (copy of the pixels into its buffer) and of the SPI driver. The task waits for the end of each transfer. Thus the decoder does not run during a transfer.

### Download over Wi-Fi

The device downloads a file of 1 MiB (random data) 7 times from `python3 -m http.server` on a Mac. The time starts before the request and stops after the last byte.

| Wi-Fi power save | Read size | Median | Minimum | Maximum |
|------------------|-----------|--------|---------|---------|
| `min` (ESP-IDF default) | 4 KiB | 405 KiB/s | 331 KiB/s | 421 KiB/s |
| `none` | 4 KiB | 341 KiB/s | 259 KiB/s | 385 KiB/s |
| `min` | 16 KiB | 409 KiB/s | 337 KiB/s | 434 KiB/s |

- The response headers come after 25 to 36 ms (median).
- The power save mode and the read size do not change the speed. The variation of Wi-Fi is larger.
- The probable limit is the TCP receive window of ESP-IDF: 5760 bytes (`CONFIG_LWIP_TCP_WND_DEFAULT`). The server sends only one window before an acknowledgment. At 405 KiB/s, this is one window each 14 ms, a usual round trip time on Wi-Fi.
- A larger window can give more speed. This is not measured.

### JPEG

The ROM of the ESP32 has the decoder TJpgDec R0.01. It decodes baseline JPEG only, and gives RGB888 blocks of one MCU. The file is in RAM. Each value is the median of 10 measures (the range is less than 0.3 ms).

| File | Size | MCU | Decode only | Decode and display |
|------|------|-----|-------------|--------------------|
| Photo, 4:2:0 (ffmpeg, `-q:v 3`) | 17 038 bytes | 16 x 16 | 57.3 ms | 105.6 ms |
| Photo, 4:4:4 (Pillow, quality 90) | 27 215 bytes | 8 x 8 | 85.1 ms | 136.1 ms |

The ROM decoder refuses the 4:4:4 JPEG of ffmpeg (`JDR_FMT3`). ffmpeg writes the sampling factor 1x2 for each component, and TJpgDec R0.01 accepts only 1x1, 2x1 and 2x2 for the luminance.

### PNG

The bench decodes PNG as a stream: inflate (miniz_oxide 0.8) with a window of 32 KiB, and 2 rows. The decoder uses approximately 49 KiB.

The crate png 0.17 is not usable without PSRAM. For a 240 x 240 RGB image (173 KB of raw data), its code asks for one block of 128 KiB or more. In the first install, the bench firmware stopped during the first PNG test. The device has no serial log, thus this allocation failure is the probable cause, from the code.

| File | Size | Source | Decode only | Decode and display | Total |
|------|------|--------|-------------|--------------------|-------|
| Dashboard (flat colors and text), RGB 8 bits | 8 408 bytes | RAM | 30.6 ms | 81.3 ms | |
| Dashboard | 8 408 bytes | stream | | 121.2 ms (with the request) | 136.4 ms |
| Photo, RGB 8 bits | 117 910 bytes | stream | | 222.4 ms (with the request) | 587.1 ms |

- Values: median of 10 measures (RAM) or 7 measures (stream).
- In the stream test, "decode and display" is the total time less the network wait. It also contains the request and the headers (approximately 25 ms).
- The photo cannot stay in RAM with the decoder: 118 KB is more than the largest free block.
- For the photo, the network wait is 361 ms (median). One of the 7 runs took 2.2 s, with a network wait of 2.0 s.

### GIF

The bench decodes GIF with the crate gif 0.13 (indexed output, strips of 16 rows). The decoder uses approximately 40 KiB. The test files have full frames, one global palette and no transparency.

| File | Size | Source | Result |
|------|------|--------|--------|
| Flat test pattern, 4 frames | 27 670 bytes | RAM | Decode only: 9.7 ms for each frame (100 frames/s). Decode and display: 55.4 ms (18.0 frames/s). |
| Flat test pattern, 45 frames | 309 847 bytes | stream | 13.5 frames/s end to end. Network wait: 0.6 s of 3.3 s. |
| Photo zoom, 45 frames | 2 202 889 bytes (49 KB for each frame) | stream | 4.4 frames/s end to end. Network wait: 5.3 s of 10.3 s. |
| Photo zoom, Wi-Fi power save `none` | 2 202 889 bytes | stream | 4.1 frames/s end to end. Network wait: 6.1 s of 10.9 s. |

- Without the network wait, a photo frame takes 111 ms: (10 312 ms - 5 315 ms) / 45 frames.
- The flat file and the photo file of 45 frames cannot stay in RAM.

### GIF from the flash

The minicube firmware 0.4.0 measured the animation of marbre on the device (2026-11-22). The file comes from ffmpeg and `gifsicle -O3`: 759 620 bytes, 68 frames, 15 frames/s, one global palette, frames that cover only the changed rectangle, with a transparent index. The firmware reads the file from LittleFS, composes each frame in a canvas of palette indexes (57 600 bytes), and sends only the changed area to the display.

| Measure | Value |
|---------|-------|
| Time to decode and show one frame | 62 ms on average, 70 ms at most |
| Real speed of a loop | 15.0 frames/s (the speed of the file) |
| Smallest free internal RAM after a frame | 65.4 KiB (largest block 52 KiB) |

- The file and the speed of the frames do not depend on the network: the device downloads the file one time.
- A frame of this file takes 62 ms, thus the limit of 15 frames/s of the model `minicube` in marbre is near the limit of the device for this content. The firmware gives the real speed of each file to marbre (header `Animation-Stats`).

### MJPEG

An MJPEG file is a sequence of baseline JPEG images (`ffmpeg -f mjpeg`, 4:2:0, `-q:v 5`). The bench decodes each image with the ROM decoder.

| File | Size | Source | Result |
|------|------|--------|--------|
| Photo zoom, 5 frames | 64 031 bytes (12.8 KB for each frame) | RAM | Decode only: 50.7 ms for each frame (19.7 frames/s). Decode and display: 99.7 ms (10.0 frames/s). |
| Photo zoom, 45 frames | 635 518 bytes (14.1 KB for each frame) | stream | 5.9 frames/s end to end. Network wait: 2.9 s of 7.6 s. Decode and display: 104.3 ms for each frame. |
| Photo zoom, Wi-Fi power save `none` | 635 518 bytes | stream | 6.2 frames/s end to end. Network wait: 2.5 s of 7.3 s. |

In the stream test, the bench reads the network between the frames. The network and the decoder do not work at the same time.

### Meaning of "decode only"

"Decode only" is the decoder output without the display. This output is not the same for each format:

- JPEG: RGB888 blocks. The ROM decoder also does the color conversion from YCbCr.
- PNG: unfiltered rows, without the conversion to RGB565.
- GIF: palette indexes, without the palette lookup.

Thus the "decode only" values of 2 formats do not measure the same work. "Decode and display" has the same work for all the formats: the conversion to RGB565 and the display.

### Free RAM during the tests

| Test | Smallest free internal RAM |
|------|----------------------------|
| Display | 142.9 KiB |
| Download, read size 16 KiB | 129.2 KiB |
| JPEG 4:4:4 | 111.0 KiB |
| PNG (RAM and stream) | 83.5 KiB |
| GIF from RAM (file of 27 KB) | 79.3 KiB |
| GIF stream | 97.9 KiB |
| MJPEG from RAM (file of 64 KB) | 70.5 KiB |
| MJPEG stream (frame buffer of 64 KiB) | 64.1 KiB |

## Limits of path B

These estimates are not measured. They use the measured decoders: the ROM JPEG decoder, gif 0.13 and miniz_oxide. A faster JPEG decoder (compiled, not in ROM) is not measured.

- MJPEG: the ROM decoder alone gives 19.7 frames/s (50.7 ms). With the SPI floor of the display (23.0 ms), one frame after the other takes 73.7 ms (13.6 frames/s). This is less than B2 (15 frames/s), also with a perfect display path. Thus B2 needs a firmware where the display and the network work during the decode (DMA and the second core). Such a firmware is much more complex.
- Photo GIF: a 240 x 240 photo frame has approximately 48 KiB. At 10 frames/s, the download needs 478 KiB/s, and the measured speed is 405 KiB/s. Also, without PSRAM, the device must download the file again for each loop.
- A larger TCP window can decrease the network time, but it needs more internal RAM. The device has only 149 KiB free.
- The next SPI clock after 40 MHz is 80 MHz. This is more than the write clock of the ST7789 datasheet (62.5 MHz). This is not tested.

## Method

### Bench firmware

`firmware/bench/` is a test firmware. It reuses the library `firmware/device/` (Wi-Fi, HTTP server, OTA, report) and the safety rules of the minicube firmware: no NVS, no flash write in the tests, no validation of the application. A restart starts the official firmware again.

Build settings of the bench only (`firmware/bench/sdkconfig.defaults`):

- `CONFIG_SPIRAM=y`, `CONFIG_SPIRAM_IGNORE_NOTFOUND=y`, `CONFIG_SPIRAM_USE_MALLOC=y`. The PSRAM speed stays at the default (40 MHz).
- `CONFIG_ESP32_REV_MIN_3=y`: no PSRAM cache workaround (the chip is v3.1).
- `CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ_240=y`: the official firmware also runs at 240 MHz. The ESP-IDF default is 160 MHz.
- The Wi-Fi and lwIP settings stay at the ESP-IDF defaults, as in the minicube firmware.
- The bench and its decoders (gif, weezl, miniz_oxide 0.8) use `opt-level = 3`. The minicube and rescue firmwares do not change.
- The measures used a build where adler2 and the std copy of miniz_oxide also had `opt-level = 3`. This build changed the std of the other firmwares. Thus the final `Cargo.toml` does not have these 2 overrides. adler2 does the checksum of the PNG data: the difference is probably a few milliseconds for each PNG image.

The build command gives the bench its own ESP-IDF settings and its own target folder (`work/firmware/target-minicube-bench/`). The generated `sdkconfig` of the build had `CONFIG_SPIRAM=y` and 240 MHz. `GET /` of the bench shows that the build has the PSRAM support, then the result of the PSRAM search.

Each test is an HTTP endpoint. A worker thread with a stack of 32 KiB runs one test at a time. Each test measures the time with `Instant` (esp_timer). Between 2 measures, a pause of 2 ms lets the idle tasks run. The pause is not in the measured time. Each test reads the free internal RAM after each step and gives the smallest value.

### Test files

`firmware/bench/make-test-files.sh` makes the test files in `work/bench/` (not in git). The photo is the macOS user picture `/Library/User Pictures/Animals/Zebra.heic`, with much detail. The files are 240 x 240 pixels.

| File | Contents |
|------|----------|
| `random-1m.bin` | 1 MiB of random data |
| `photo-240.png` | Photo, RGB 8 bits (117 910 bytes) |
| `photo-240.jpg` | Photo, baseline JPEG 4:2:0 |
| `photo-240-444.jpg` | Photo, baseline JPEG 4:4:4 |
| `dashboard-240.png` | Flat colors and text, as a larapaper screen |
| `zoom-240.gif` | Zoom on the photo, 45 frames, 15 frames/s, ordered dithering |
| `flat-240.gif` | ffmpeg test pattern `testsrc2`, 45 frames, no dithering |
| `flat-240-short.gif` | The first 4 frames of the test pattern, for the test from RAM |
| `zoom-240.mjpeg` | Zoom on the photo, 45 JPEG images |
| `zoom-240-short.mjpeg` | The first 5 images, for the test from RAM |

### Network

- The device and the Mac are on the same Wi-Fi network (channel 13). The device RSSI was -62 to -69 dBm. The Mac also uses Wi-Fi, thus each packet goes through the access point 2 times.
- The Mac serves only `work/bench/`. The folder `work/` also contains the Wi-Fi password: do not serve it.

### Procedure

1. Run `firmware/bench/make-test-files.sh` in the root folder of the repository.
2. Build the image: `mise exec -- uv run --project tools minicube-tools firmware build minicube-bench`.
3. Start the server: `python3 -m http.server 8000 --bind <Mac address> --directory work/bench`.
4. Install `work/firmware/minicube-bench.bin` with the page `/update` of the official firmware.
5. Read `GET /` of the device: PSRAM, chip package, free RAM, Wi-Fi.
6. Do the tests with `curl`, in this order. Each test gives its results as text.
7. Send `POST /reboot?confirm=yes`. The bootloader starts the official firmware again.

```sh
device=http://<device address>
files=http://<Mac address>:8000
curl "$device/bench/display?count=30"
curl "$device/bench/download?url=$files/random-1m.bin&count=7&read=4096"
curl "$device/bench/download?url=$files/random-1m.bin&count=7&read=16384"
curl "$device/bench/jpeg?url=$files/photo-240.jpg&count=10"
curl "$device/bench/jpeg?url=$files/photo-240-444.jpg&count=10"
curl "$device/bench/png?url=$files/dashboard-240.png&source=memory&count=10"
curl "$device/bench/png?url=$files/dashboard-240.png&source=stream&count=7"
curl "$device/bench/png?url=$files/photo-240.png&source=stream&count=7"
curl "$device/bench/gif?url=$files/flat-240-short.gif&source=memory&loops=5"
curl "$device/bench/gif?url=$files/flat-240.gif&source=stream"
curl "$device/bench/gif?url=$files/zoom-240.gif&source=stream"
curl "$device/bench/mjpeg?url=$files/zoom-240-short.mjpeg&source=memory&loops=4"
curl "$device/bench/mjpeg?url=$files/zoom-240.mjpeg&source=stream"
# Variants without Wi-Fi power save. The other tests use "min".
curl -X POST "$device/wifi?confirm=yes&power-save=none"
curl "$device/bench/download?url=$files/random-1m.bin&count=7&read=4096"
curl "$device/bench/mjpeg?url=$files/zoom-240.mjpeg&source=stream"
curl "$device/bench/gif?url=$files/zoom-240.gif&source=stream"
curl -X POST "$device/wifi?confirm=yes&power-save=min"
```

The URL of a test file must not contain `&`: the device does not decode the query.

### Installs

The bench firmware was installed 2 times:

1. The first install gave the display, download and JPEG results. Then the firmware stopped during the PNG test with the crate png 0.17 (probable cause: allocation failure), and the bootloader started the official firmware again.
2. The second install has the stream PNG decoder. Before this install, a test on the Mac compared the decoder with Pillow on 16 PNG types (bit depths 1 to 16, palette, gray, alpha, the 5 filter types, an odd size): the pixels were identical. This install gave the PNG, GIF and MJPEG results.

After the measures, a code review added more checks: the largest free block before a decode, and the end of an MJPEG stream. These checks do not change the measured paths.
