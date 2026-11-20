# minicube firmware

The minicube firmware (`firmware/minicube/`, version 0.2.1) is the permanent firmware of the Cube-Max. It is a TRMNL client of a larapaper server (path A, see [larapaper.md](larapaper.md) and [performance.md](performance.md)). It also has internal screens: the clock now, and the Monitor screen (AIDA64) in a later task.

This file gives the behavior, the settings, the endpoints, the validation, the safe mode, and the results of the tests on the device (2026-11-20).

## Parts of the code

| Crate | Contents |
|-------|----------|
| `firmware/minicube` | The firmware: start, screens, client, endpoints, validation, safe mode |
| `firmware/logic` (`minicube-logic`) | Code without ESP-IDF, with tests on the computer: TRMNL messages, retry times, touch pad events, night schedule, form decode, settings, rule of the safe mode |
| `firmware/device` (`minicube-device`) | Code that the 3 firmwares share: Wi-Fi, HTTP server, OTA, report, PNG decoder, heap functions |

Run the tests of `minicube-logic` on the computer:

```sh
mise exec -- uv run --project tools minicube-tools rust run -- cargo test -p minicube-logic --target aarch64-apple-darwin
```

The minicube firmware has its own ESP-IDF settings (`firmware/minicube/sdkconfig.defaults`) and its own target folder (`work/firmware/target-minicube/`):

- `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE=y`: an image that minicube writes starts in the OTA state "new". If this image does not mark itself as valid, the bootloader goes back to the previous image.
- `CONFIG_ESP_TASK_WDT_PANIC=y` with 60 s: a blocked main loop causes a panic, then a restart.
- `CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ_240=y`, as the official firmware and the bench.
- `CONFIG_ESP_MAIN_TASK_STACK_SIZE=20480`: the main loop does the TLS handshake.
- `CONFIG_MBEDTLS_CERTIFICATE_BUNDLE_DEFAULT_CMN=y`: the common root certificates contain ISRG Root X1.

The rescue and bench firmwares keep the rollback option off. With this option, ESP-IDF refuses an OTA update while the running application is "pending verify", and these 2 firmwares never leave this state.

## Start

1. The firmware reads a record in the RTC memory (section `.rtc_noinit`, address `0x50000000`). After 3 abnormal restarts in a row, it starts in the [safe mode](#safe-mode).
2. It opens the NVS namespace `minicube`, and reads the trace of the previous start (see [Trace of the start](#trace-of-the-start)).
3. At the first start, the namespace has no settings. The firmware writes the Wi-Fi network of the build and the defaults.
4. It starts the backlight and the display. The display shows the version and the Wi-Fi network.
5. It joins the Wi-Fi network. The first attempt takes 30 s at most. If it fails, the station continues to try each 10 s.
6. It starts SNTP, the HTTP server and the touch pad.
7. The main loop starts. If the application is "pending verify" and has not had a manual validation, the TRMNL client stays paused.

The firmware never erases the NVS partition. The partition also holds the data of the official firmware (namespaces `misc`, `nvs.net80211`, `phy`, `dhcp_state`). If the partition does not open, the firmware keeps its settings in RAM, and `GET /` gives the error.

## Screens

| Screen | Contents |
|--------|----------|
| Server | The last image of larapaper (PNG, 240 x 240). Without an image, a text: for example "Waiting for the server image" or "larapaper does not know this device". |
| Clock | Hours and minutes in large seven-segment digits, the date, and a status line ("No Wi-Fi", "Server offline"). Without the NTP time, `--:--`. |
| Status | Version, Wi-Fi network and IP address, server, device ID, validation state, and the setup access point (name, password, URL) when it is open. |

The screen changes only with the touch pad or the endpoint `/screen`. Exceptions:

- If the server has 3 errors in a row, the device shows the clock. When the server answers again, the server screen comes back.
- While the setup access point is open, the device shows the status screen.

The display keeps an image only while it shows it. Thus a change to the server screen downloads the image again.

## Touch pad

| Action | Result |
|--------|--------|
| Click (touch of less than 1 s) | Next screen: server, clock, server |
| Double click (2 clicks, gap of 500 ms or less) | Server screen and a new `/api/display` request: larapaper gives the next image of the playlist |
| Touch of 5 s | Opens the setup access point and shows the status screen. A second touch of 5 s closes the access point. |

The firmware reads the pad each 25 ms. A touch starts after 2 raw values in a row below 80 % of the baseline. It stops after 2 raw values in a row above 85 % of the baseline. The baseline follows a slow change of the value without a touch.

A click gives its event 500 ms after the end of the touch: the decoder waits for a second click. Do not touch the pad during the first second after the start: the firmware then reads the baseline.

## TRMNL client

The client uses the TRMNL BYOS protocol of larapaper, with HTTPS (`crt_bundle_attach`, common root certificates). It uses one TLS connection at a time. The image has the same host as the API, thus the client uses the connection of `/api/display` again for the image.

### Cycle

1. If the client has no API key, it sends `GET /api/setup` with the headers `ID` (MAC address) and `model-id: minicube`. It keeps the API key and the friendly ID in the NVS.
2. It sends `GET /api/display`, with the headers `ID`, `Access-Token`, `FW-Version`, `Model`, `Width`, `Height`, `RSSI`, `Refresh-Rate`, `Update-Source` and `Reset-Reason`.
3. If `filename` changes and the server screen is visible, it downloads the image and decodes it during the download. The decoder sends strips of 16 rows to the display. The file never stays in RAM.
4. It waits `refresh_rate` seconds (15 s to 3600 s), then it starts again.

The client sends `POST /api/log` on the open connection after a correct `/api/display`. The log entries are the errors since the last request, with the free heap and the largest free block. The device keeps up to 8 entries in RAM, not in the NVS.

### Errors

| Event | Result |
|-------|--------|
| No Wi-Fi, network error, HTTP status other than 200 and 404 | The current image stays. Next attempt after 30 s, 60 s, 120 s, 300 s, then each 900 s. After 3 errors in a row, the clock screen. |
| `/api/display` or `/api/setup` gives 404 with the JSON body of larapaper | larapaper does not know the device. The API key stays. The next cycle sends `/api/setup` first, then `/api/display`, each 60 s. |
| 404 without the JSON body of larapaper | A server error (for example a proxy in front of a stopped larapaper) |
| Image download error | The client downloads the same `image_url` again, with the same retry times. A new `/api/display` request would change the playlist. |
| The image is not a PNG of 240 x 240 pixels, or the PNG is not correct | The client does not download this `filename` again. The server screen shows a message. For example, larapaper sends `setup-logo.bmp` (800 x 480) without a playlist. |
| `update_firmware`, `reset_firmware` | The client ignores them, and `GET /` shows them. |

Each `/api/display` request advances the playlist of larapaper. Thus the client sends at most one request each 5 s. larapaper accepts 60 requests in 1 minute for all the devices.

### PNG decoder

The decoder (`firmware/device/src/png.rs`) has a window of 32 KiB, the inflate state, an input buffer and 2 rows: 51.7 KiB for 240 pixels, measured on the computer. It accepts all the PNG color types and bit depths without interlace. A test on the computer compared its output with the generator values of 18 files: all the color types and bit depths, the 5 filters, and split IDAT chunks. It found 0 differences.

The client allocates the decoder buffers after the TLS handshake, and frees them after each image. The other choice, buffers allocated one time, gave 12 KiB less free RAM (see [Measurements](#measurements-on-the-device)).

## Settings

The firmware keeps its settings in the NVS namespace `minicube`. It writes a key only if its value changes.

| Key | Contents | Default |
|-----|----------|---------|
| `wifi_ssid`, `wifi_pass` | Wi-Fi network | Values of the build (`work/device/http/.sys/config.json`) |
| `server_url` | URL of larapaper | `https://example.com` |
| `tz` | Time zone, POSIX format | `CET-1CEST,M3.5.0,M10.5.0/3` (Europe/Paris) |
| `ntp_server` | First NTP server | `pool.ntp.org` |
| `day_level`, `night_level` | Backlight level, 0 to 255 | 255, 20 |
| `night_start`, `night_end` | Night period, minutes after midnight | 22:00, 07:00 |
| `api_key`, `friendly_id` | Credentials of larapaper | From `/api/setup` |
| `auto_valid` | 1 after the first manual validation | none |
| `boot_stage`, `last_fault` | [Trace of the start](#trace-of-the-start) | none |

Change the settings with `POST /config`. The body is a URL-encoded form with the field names `wifi_ssid`, `wifi_password`, `server_url`, `time_zone`, `ntp_server`, `day_level`, `night_level`, `night_start` and `night_end`. The times have the format `HH:MM`. The endpoint checks all the fields before it changes a value:

```sh
curl -X POST --data 'confirm=yes&night_start=23:00&night_level=10' http://<address>/config
```

- The device applies a change 2 s after the response. Read the result in `GET /`, line "Last settings change".
- A change of the Wi-Fi network takes up to 30 s. If the new network does not connect, the previous network stays.
- A change of `server_url` deletes the API key: the next cycle sends `/api/setup`.
- No change of the settings restarts the device. Before the validation, a restart starts the previous firmware.

### Setup access point

Touch the pad for 5 s, or send `POST /setup-ap?confirm=yes&open=1`. The access point `minicube-setup` opens beside the station, with WPA2 and a random password of 8 characters. The status screen shows the password and the URL (`http://192.168.71.1/setup`). The page `/setup` sends the Wi-Fi network and the server URL to `/config`.

The access point also opens without a touch, after 10 min without a station connection. It closes after 15 min, or after a correct change of the Wi-Fi network. While the access point is open, the station does not try to connect: a scan of the station changes the channel of the access point.

## Endpoints

Each `POST` endpoint needs `confirm=yes`. The endpoints have no token yet. A later task adds a device token (see [Limits](#limits)).

| Endpoint | Result |
|----------|--------|
| `GET /` | Report of the device and of the firmware. It does not show the Wi-Fi password or the API key. |
| `GET /setup` | Form of the setup access point |
| `POST /config` | Changes the settings (see [Settings](#settings)) |
| `POST /validate` | Marks the application as valid, and writes `auto_valid` |
| `POST /ota` | Writes the body (an application image) to the other partition. Answers 409 while the application is "pending verify". |
| `POST /reboot` | Restarts. While the application is "pending verify", it answers 409 unless the URL has `rollback=yes`. |
| `POST /boot-official` | Selects the other application partition, then restarts |
| `POST /client?step=display\|image&run=0\|1&keep_decoder=0\|1` | Commands of the client for the tests: one request, one image, the automatic cycle, the decoder buffers |
| `POST /screen?name=server\|clock\|status` | Shows a screen |
| `POST /refresh` | Sends `/api/display` now |
| `POST /setup-ap?open=0\|1` | Opens or closes the setup access point |

Version 0.2.0 also had `POST /panic`: it stopped the firmware with a panic, for the test of the safe mode. Version 0.2.1 does not have it.

This firmware has no `/flash` and no `/partitions.bin`: the flash contains the Wi-Fi password and the API key.

## Validation and updates

After an installation, the application is "pending verify". In this state, each restart and each power cut starts the previous firmware.

- **First installation** (from the official firmware): the client starts paused. Do the tests, start the client with `POST /client?confirm=yes&run=1`, and let the device run for 2 hours or more. Read `GET /` at regular intervals: the free heap and the heap minimums must stay stable. Then send `POST /validate?confirm=yes`. After the validation, the bootloader does not go back to the official firmware any more.
- **Next versions**: the new version validates itself after 2 min, a station connection, a correct `/api/display`, an image on the display and no error. If it does not validate itself, a restart starts the previous firmware.

The validation does not remove the official firmware: it stays in app0, and `POST /boot-official` starts it. Only an update with `/ota` of minicube writes app0. Until the owner removes the official firmware, install each new version through the official firmware:

1. Send `POST /boot-official?confirm=yes`. The official firmware starts.
2. Send the new image to `/update` of the official firmware (see [Install from the official firmware](#install-from-the-official-firmware)). The image goes to app1.
3. The new version starts "pending verify", and validates itself after its checks. If it does not, a restart starts the official firmware.

To install the official firmware again after an update with `/ota` of minicube, send `work/vendor/FW_Cube-Max_V3.3.45EN.bin` to `/ota`.

### Install from the official firmware

```sh
curl -sS -o /dev/null -w '%{http_code} %{time_total}\n' -F "firmware=@work/firmware/minicube.bin" http://<address>/update
```

A correct upload answers 200 with the text "Update Success! Rebooting...". An empty body is not a correct upload: send the file again.

## Safe mode

The RTC record counts the abnormal restarts in a row: panic, watchdog, brownout, and a software restart that the firmware did not ask for. A power on, `/reboot`, `/ota` and the restart for a fragmented heap set the counter to 0. After 10 min of normal work, the counter goes back to 0.

After 3 abnormal restarts in a row, the firmware starts in the safe mode. This mode uses only the parts of the rescue firmware: the Wi-Fi network of the build (then the access point `minicube-rescue`), and an HTTP server with `/`, `/ota`, `/reboot` and `/boot-official`. It does not use the NVS, the display, the touch pad or the client. Only `/reboot` and `/ota` stop the safe mode.

The safe mode cannot start before the validation: then a restart starts the previous firmware.

Test on the device (2026-11-20, version 0.2.0, after the validation): 3 times `POST /panic` gave the crash counter 1, then 2, then the safe mode. The safe mode answered `GET /` (free heap 186 KiB) and `404` for `/setup`. Then `/reboot` started the normal mode with the counter 0. If the safe mode does not answer, a power cut sets the counter to 0 and starts the normal mode.

## Trace of the start

The device has no serial access, and before the validation a fault starts the previous firmware. Thus the firmware writes a trace in its NVS namespace:

- `boot_stage`: the last step of the start (1 settings to 9 main loop), then 10 after 1 minute of work.
- `last_fault`: the text of a panic (panic hook) or of a fatal error.

The next start of minicube shows the trace in `GET /`, line "Previous start". An abort, a stack overflow or a watchdog reset skips the panic hook: then only the step tells where the start stopped.

## Memory and watchdog

- The client checks the free RAM before each TLS connection (40 KiB, a block of 18 KiB) and before the decoder. A failed Rust allocation stops the firmware, thus the check comes first.
- The client uses the TLS connection of the API for the image only if the image is on the same server: the connection keeps the API key in its headers.
- After the validation, if the largest free block stays less than 18 KiB during 3 cycles, the device restarts. This restart does not count as a crash.
- The main loop uses the task watchdog. Each network operation has a limit of 15 s (API) or 20 s (image), and the client resets the watchdog between the operations.

## Measurements on the device

Installations 3, 4 and 5 of 2026-11-20, with a larapaper server (HTTPS), and the 2 test recipes of [larapaper.md](larapaper.md).

| Step | Smallest free internal RAM | Largest free block |
|------|----------------------------|--------------------|
| After the start (Wi-Fi, HTTP server, SNTP, touch pad) | 155.9 KiB (159 596 bytes) | |
| `/api/setup` and `/api/display`, 2 TLS handshakes | 91.0 KiB | 92 KiB after the request |
| `/api/display` only | 95.4 to 105.7 KiB | 108 KiB after the request |
| Image download and decode, decoder buffers for each image | 51.1 to 58.7 KiB | 50 to 54 KiB |
| Request, decoder buffers kept | 40.3 KiB | 54 KiB after the request |
| Image download and decode, decoder buffers kept | 47.4 KiB | 44 KiB |

- The free RAM after the start is 155.9 KiB. The bench gave 149.3 KiB, with its own buffers.
- Smallest free stack: main task 11 948 bytes of 20 480, HTTP server 8 632 bytes of 12 288.
- The upload of the image to `/update` of the official firmware took 14.5 s to 43.7 s.
- A change of the Wi-Fi network with a wrong password: the device lost the network for 31 s, then joined the previous network again, without a restart.
- `/panic`: after the return to the official firmware and a new installation, `GET /` showed the crash counter 1 and the text of the panic. Thus the RTC record and the NVS trace stay after a start of the official firmware.

## Test log

| Installation | Result |
|--------------|--------|
| 1 | The upload gave an empty body: the official firmware did not install the image. The trace of installation 2 ("no trace") confirmed it. |
| 2 | Correct start. A change of the Wi-Fi network with a wrong password left the device without Wi-Fi: ESP-IDF refuses `esp_wifi_set_config` while the station tries to connect (`ESP_ERR_WIFI_STATE`). Correction: the driver stops before a new station configuration. |
| 3 | Correct start, cycle, Wi-Fi change and return. A double click gave a click: the raw value of the pad falls to approximately 3, and a moving average saw the end of a touch 350 ms late. Correction: 2 raw values in a row, each 25 ms. |
| 4 | Correct start, double click, clock, night schedule, setup access point. Then a test of 2 hours: 125 cycles, 0 error, free heap 159 220 to 159 256 bytes, smallest free heap of the cycles 53.5 KiB without change. |
| Validation | `POST /validate` on version 0.2.0. The OTA state became "valid", and app0 kept the official firmware. |
| Safe mode | 3 times `POST /panic`: the crash counter gave 1, 2, then the safe mode. `/reboot` started the normal mode again. |
| 5 | Version 0.2.1 through `/boot-official`, then `/update` of the official firmware. The official firmware started from the validated minicube. Version 0.2.1 validated itself after 130 s. |

## Limits

- No device token: each device of the local network can install a firmware or change the settings. Use the firmware only on a network that you trust. A later task adds the token.
- No cache of the last image: after a restart without the server, the device shows the clock. A later task adds a cache in LittleFS, after the removal of the official firmware.
- No update through the server: larapaper has no page to send a firmware. A later study looks at an own server (Rails) or Home Assistant.
- No Monitor screen yet: a later task adds it.
