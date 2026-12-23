# minicube firmware

The minicube firmware (`firmware/minicube/`) is the permanent firmware of the Cube-Max. `VERSION` at the root of the repository gives its last release. It is a TRMNL client of a marbre server, with the extensions of marbre: GIF files, firmware updates and the backlight setting ([trmnl-protocol.md](trmnl-protocol.md)). It also works with larapaper, with PNG images only (path A, see [performance.md](performance.md)). It also has internal screens: the clock now, and the Monitor screen (AIDA64) in a later task.

The image of the firmware is general: it has no Wi-Fi network and no server. The device keeps these settings in its NVS (see [Configuration of a new device](#configuration-of-a-new-device)).

This file gives the behavior, the settings, the endpoints, the validation, the updates, the safe mode, and the results of the tests on the device (2026-11-20 and 2026-11-22).

## Parts of the code

| Crate | Contents |
|-------|----------|
| `firmware/minicube` | The firmware: start, screens, client, GIF cache and player, firmware updates, endpoints, validation, safe mode |
| `firmware/logic` (`minicube-logic`) | Code without ESP-IDF, with tests on the computer: TRMNL messages and the extensions of marbre, composition of the GIF frames, rules of the cache, check of a firmware image, retry times, touch pad events, night schedule, form decode, settings, rules of the safe mode and of the validation limit |
| `firmware/device` (`minicube-device`) | Code that the 3 firmwares share: Wi-Fi, HTTP server, OTA with the SHA-256 check, report, PNG decoder, heap functions |

Run the tests of `minicube-logic` on the computer:

```sh
mise exec -- uv run --project tools minicube-tools rust run -- cargo test -p minicube-logic --target aarch64-apple-darwin
```

The minicube firmware has its own ESP-IDF settings (`firmware/minicube/sdkconfig.defaults`), its own target folder (`work/firmware/target-minicube/`), and the ESP-IDF component `joltwallet/littlefs` (`firmware/minicube/Cargo.toml`, version in `firmware/components_esp32.lock`). The build command gives `ESP_IDF_SYS_ROOT_CRATE=minicube` and `CARGO_WORKSPACE_DIR=firmware`: without these 2 values, esp-idf-sys does not find the component. The settings are:

- `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE=y`: an image that minicube writes starts in the OTA state "new". If this image does not mark itself as valid, the bootloader goes back to the previous image.
- `CONFIG_ESP_TASK_WDT_PANIC=y` with 60 s: a blocked main loop causes a panic, then a restart.
- `CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ_240=y`, as the bench.
- `CONFIG_ESP_MAIN_TASK_STACK_SIZE=20480`: the main loop does the TLS handshake.
- `CONFIG_MBEDTLS_CERTIFICATE_BUNDLE_DEFAULT_CMN=y`: the common root certificates contain ISRG Root X1.

The rescue and bench firmwares keep the rollback option off. With this option, ESP-IDF refuses an OTA update while the running application is "pending verify", and these 2 firmwares never leave this state.

## Start

1. The firmware reads a record in the RTC memory (section `.rtc_noinit`, address `0x50000000`). After 3 abnormal restarts in a row, it starts in the [safe mode](#safe-mode).
2. It opens the NVS namespace `minicube`, and reads the trace of the previous start (see [Trace of the start](#trace-of-the-start)).
3. At the first start, the namespace has no settings. The firmware writes the defaults, without a Wi-Fi network and without a server.
4. It starts the backlight and the display. The display shows the version and the Wi-Fi network.
5. It joins the Wi-Fi network. The first attempt takes 30 s at most. If it fails, the station continues to try each 10 s.
6. It starts SNTP, the HTTP server and the touch pad.
7. If the settings have no Wi-Fi network or no server, the setup access point opens (see [Configuration of a new device](#configuration-of-a-new-device)).
8. If the application is valid, the firmware mounts the [GIF cache](#gif-files).
9. The main loop starts. If the application is "pending verify" and has not had a manual validation, the TRMNL client stays paused.

The firmware never erases the NVS partition. The partition also holds the data of the official firmware (namespaces `misc`, `nvs.net80211`, `phy`, `dhcp_state`). If the partition does not open, the firmware keeps its settings in RAM, and `GET /` gives the error.

## Screens

| Screen | Contents |
|--------|----------|
| Server | The last image of the server: a PNG image (240 x 240), or a GIF file in a loop. Without an image, a text: for example "Waiting for the server image" or "The server does not know this device". |
| Clock | Hours and minutes in large seven-segment digits, the date, and a status line ("No Wi-Fi", "Server offline"). Without the NTP time, `--:--`. |
| Status | Version, Wi-Fi network and IP address, server, device ID, validation state, and the setup access point (name, password, URL) when it is open. |

The screen changes only with the touch pad or the endpoint `/screen`. Exceptions:

- If the server has 3 errors in a row, the device shows the clock. When the server answers again, the server screen comes back.
- While the setup access point is open, the device shows the status screen.

The display keeps an image only while it shows it. Thus a change to the server screen downloads a PNG image again. A GIF file comes again from the cache, without a download.

## Touch pad

| Action | Result |
|--------|--------|
| Click (touch of less than 1 s) | Next screen: server, clock, server |
| Double click (2 clicks, gap of 500 ms or less) | Server screen and a new `/api/display` request: larapaper gives the next image of the playlist |
| Touch of 5 s | Opens the setup access point and shows the status screen. A second touch of 5 s closes the access point. |

The firmware reads the pad each 25 ms. A touch starts after 2 raw values in a row below 80 % of the baseline. It stops after 2 raw values in a row above 85 % of the baseline. The baseline follows a slow change of the value without a touch.

A click gives its event 500 ms after the end of the touch: the decoder waits for a second click. Do not touch the pad during the first second after the start: the firmware then reads the baseline.

## TRMNL client

The client uses the TRMNL BYOS protocol, with the extensions of marbre, over HTTPS (`crt_bundle_attach`, common root certificates). It uses one TLS connection at a time. The image and the firmware have the same host as the API, thus the client uses the connection of `/api/display` again for them.

### Cycle

1. If the client has no API key, it sends `GET /api/setup` with the headers `ID` (MAC address) and `model-id: minicube`. It keeps the API key and the friendly ID in the NVS.
2. It sends `GET /api/display`, with the headers `ID`, `Access-Token`, `FW-Version`, `Model`, `Width`, `Height`, `RSSI`, `Refresh-Rate`, `Update-Source`, `Reset-Reason`, and the [headers of the extensions](#headers-of-the-extensions).
3. If the response gives a backlight setting, the firmware applies it (see [Backlight setting of marbre](#backlight-setting-of-marbre)).
4. If the response gives a firmware update, the client installs it (see [Updates from the server](#updates-from-the-server)).
5. If `filename` changes and the server screen is visible:
   - A PNG image (no `image_type`, or another type than `image/gif`): the client downloads it and decodes it during the download. The decoder sends strips of 16 rows to the display. The file never stays in RAM.
   - A GIF file (`image_type: image/gif`): the client downloads it into the cache, then the player shows it (see [GIF files](#gif-files)).
6. It waits `refresh_rate` seconds (15 s to 3600 s), then it starts again.

The client sends `POST /api/log` on the open connection after a correct `/api/display`. The log entries are the errors since the last request, and the speed of the first loop of each GIF file, with the free heap and the largest free block. The device keeps up to 8 entries in RAM, not in the NVS.

Each message ends with the uptime of the device and the number of Wi-Fi disconnections since the start: `(uptime <seconds> s, Wi-Fi disconnections <n>)`. The uptime is the `uptime` of `Device-Status`. The count is the number of lost connections of the station. It does not include the failed connection attempts and the stops that the firmware asks, for example a change of network. The message of a network error also gives the details of the error (see [Network errors in the log](#network-errors-in-the-log)).

### Headers of the extensions

| Header | Value |
|--------|-------|
| `Capabilities` | `gif` if the GIF cache works, `ota` if the application is valid, and `backlight` always. |
| `Max-Image-Bytes` | 262144: the largest PNG file. |
| `Max-Animation-Bytes` | The largest GIF file of the cache: (size of LittleFS - 256 KiB - 128 KiB) / 2, thus 1 736 704 on the Cube-Max. Only if the cache works. |
| `Max-Firmware-Bytes` | The size of the other application partition: 2 228 224 on the Cube-Max. |
| `Animation-Stats` | The measured speed of the last complete loop of a GIF file: `filename=<name>; frames=<count>; frame_ms=<average time>; max_frame_ms=<largest time>; fps=<frames for each second>`. Only after a loop. |
| `Model-Name` | `Minicube`: the name of the model in the UI of marbre. |
| `Color-Mode` | `rgb`: the screen shows colors. |
| `Device-Status` | The state of the device: `uptime=<seconds>; heap=<bytes>; max_alloc=<bytes>; partition=<label>; other_version=<version>; rejected_version=<version>`. Only with `/api/display`. |
| `Backlight` | The backlight settings of the device: `day_level=<0 to 255>; night_level=<0 to 255>; night_start=<HH:MM>; night_end=<HH:MM>`. Only with `/api/display`. See [Backlight setting of marbre](#backlight-setting-of-marbre). |

The firmware sends these headers with `/api/setup` and `/api/display`, but it sends `Device-Status` and `Backlight` only with `/api/display`. The 3 limits are exact limits of the firmware: above them, the firmware refuses the file. The speed of a GIF file depends on its content, thus the firmware measures it. marbre uses these headers to adapt the model of the device and its GIF files.

If marbre has no model `minicube`, it makes the model from `Width`, `Height`, `Model-Name` and `Color-Mode`. The device page of marbre shows `Device-Status`. The section "Device profile" of `docs/protocol.md` of marbre gives the rules.

`Device-Status` has these fields:

- `uptime`: the time since the start of the main loop, in seconds. `GET /` shows the same value.
- `heap` and `max_alloc`: the free internal RAM and its largest free block, in bytes. The firmware measures them before the TLS connection, as for the entries of `/api/log`.
- `partition`: the label of the application partition that runs, `app0` or `app1`.
- `other_version`: the version of the other application partition. The firmware reads it at the start, and after an update that did not complete. The firmware does not send this field if the bootloader cannot start the other partition. This occurs if the partition has no complete image, or an application that went back to the previous version.
- `rejected_version`: the version of the application that went back to the previous version. The firmware does not install this version again from marbre (see [Updates from the server](#updates-from-the-server)).

An update that did not complete can write the start of a new image, with its version, in the other partition. Thus the firmware sends a version only if the partition has a complete image: `esp_image_verify` checks the checksum and the SHA-256 of the full image.

The firmware does not send a text field with an incorrect value. A correct partition label has 1 to 16 letters, digits or `_`. A correct version has 1 to 31 letters, digits, `.`, `-`, `+` or `_`, and starts with a letter or a digit.

### Errors

| Event | Result |
|-------|--------|
| No Wi-Fi, network error, HTTP status other than 200 and 404 | The current image stays. Next attempt after 30 s, 60 s, 120 s, 300 s, then each 900 s. After 3 errors in a row, the clock screen. |
| `/api/display` or `/api/setup` gives 404 with a JSON body with `message` | The server does not know the device. The API key stays. The next cycle sends `/api/setup` first, then `/api/display`, each 60 s. |
| 404 without a JSON body with `message` | A server error (for example a proxy in front of a stopped server) |
| Image download error | The client downloads the same `image_url` again, with the same retry times. A new `/api/display` request would change the playlist. A GIF file on the display continues during the new attempts. |
| The SHA-256 of a GIF file is not `image_sha256` | A download error: the client downloads the file again. |
| The image is not a PNG of 240 x 240 pixels, or the PNG is not correct. A GIF file without a correct `image_sha256`, larger than `Max-Animation-Bytes`, or that the player refuses. | The client does not download this `filename` again, and removes the GIF file from the cache. The server screen shows a message. For example, larapaper sends `setup-logo.bmp` (800 x 480) without a playlist. |
| `update_firmware` without a correct `firmware_url`, `firmware_version` or `firmware_sha256` | The client ignores the update, and `GET /` shows the error. |
| `reset_firmware` | The client ignores it, and `GET /` shows it. |
| `backlight` without the 4 values, or with a value that is not correct | The firmware ignores all the object, and keeps its backlight settings. `GET /` shows the error. |

Each `/api/display` request can advance the playlist of the server. Thus the client sends at most one request each 5 s. marbre and larapaper accept 60 requests in 1 minute.

### Network errors in the log

An error of the HTTP client gives only a general code, for example `ESP_ERR_HTTP_CONNECT`. This code covers a DNS error, a refused connection, a time limit and a TLS error. After the error, ESP-IDF keeps the details of the transport. The client reads them before it closes the connection, and adds them to the message:

```text
Get https://<server>/api/display: ESP_ERR_HTTP_CONNECT after 15004 ms, esp-tls 0x8006 ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT (uptime 33 s, Wi-Fi disconnections 0)
```

The message has these parts, in this order. A detail with the value 0 is not in the message.

| Part | Meaning |
|------|---------|
| `after <n> ms` | The time of the call that gave the error. The time limit is 15 s for the API, and `image_url_timeout` for an image or a firmware. |
| `esp-tls <code> <name>` | The error of esp-tls: the step with the error (see the next table). |
| `mbedtls -0x<code>` | The error of mbedTLS, after a TLS error. For example, `-0x7280` is `MBEDTLS_ERR_SSL_CONN_EOF`: the server closed the connection. |
| `certificate flags 0x<flags>` | The flags of the certificate check of mbedTLS. |
| `errno <n> <name>` | The error of the socket. The numbers are the numbers of newlib, not of Linux: for example, `ETIMEDOUT` is 116. |
| `(uptime <n> s, Wi-Fi disconnections <n>)` | The uptime of the device, and the number of lost connections of the station since the start. Each entry of `/api/log` has them. |

| esp-tls error | Step with the error |
|---------------|---------------------|
| `ESP_ERR_ESP_TLS_CANNOT_RESOLVE_HOSTNAME` | DNS: the device did not get the address of the server. The errno can come from an earlier call. |
| `ESP_ERR_ESP_TLS_FAILED_CONNECT_TO_HOST` | TCP: the server or the network refused the connection. The errno can give the cause, for example `ECONNREFUSED` or `EHOSTUNREACH`. |
| `ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT` | TCP or TLS: no answer before the time limit. The server did not answer the TCP connection request, or it stopped during the TLS handshake. The access log of the proxy does not show this error. |
| `ESP_ERR_MBEDTLS_SSL_HANDSHAKE_FAILED` | TLS: the handshake did not complete. The code of mbedTLS gives the cause. |
| `ESP_ERR_MBEDTLS_SSL_SETUP_FAILED` | TLS: mbedTLS did not start the connection, for example without sufficient RAM (`-0x7F00`). |

### PNG decoder

The decoder (`firmware/device/src/png.rs`) has a window of 32 KiB, the inflate state, an input buffer and 2 rows: 51.7 KiB for 240 pixels, measured on the computer. It accepts all the PNG color types and bit depths without interlace. A test on the computer compared its output with the generator values of 18 files: all the color types and bit depths, the 5 filters, and split IDAT chunks. It found 0 differences.

The client allocates the decoder buffers after the TLS handshake, and frees them after each image. The other choice, buffers allocated one time, gave 12 KiB less free RAM (see [Measurements](#measurements-on-the-device)).

## GIF files

### Cache

The cache keeps the GIF files in LittleFS, on the partition `spiffs` (3 776 KiB). The official firmware kept its settings and its web pages in this partition.

- The firmware mounts the cache only when the application is valid. Before the validation, the previous firmware can need the data of the partition. Without the cache, the firmware does not send `gif`, and marbre sends the first frame of an animation as a PNG image.
- At the first mount, the partition has no file `/.minicube`. The firmware formats the partition (138 ms on the device: LittleFS writes only its superblock), then writes this file.
- Each file has the name `/gif/<key>.gif`. The key is the first 32 hexadecimal characters of `image_sha256`. The name of a file of marbre changes only when its content changes, thus the key also identifies `filename`.
- A download goes to a temporary file. The firmware computes the SHA-256 during the download, compares it with `image_sha256`, then renames the file. A cut download leaves no wrong file.
- The largest GIF file is (size - 256 KiB - 128 KiB) / 2: 1 696 KiB. The 128 KiB are for the metadata of LittleFS. Thus the cache can keep the file on the display and a new file. Before a download, the cache removes the least recently used files, never the file on the display, until 256 KiB stay free with the new file. If the space is not sufficient, the download stops, but the cache stays usable.
- After an error of LittleFS, the firmware does not send `gif` any more.
- `POST /cache?confirm=yes&clear=yes` removes all the GIF files, and clears the error of LittleFS. The next response can then give again a GIF file that the device refused.

### Player

The display has no frame buffer that the firmware can read, and the RAM cannot hold a frame in RGB565 (115 KB). Thus the player composes each frame in a canvas of palette indexes: 1 byte for each pixel, 57 600 bytes in bands of 16 rows. It sends only the changed area to the display, in strips of RGB565 pixels.

The GIF files of marbre (ffmpeg with `palettegen=stats_mode=diff` and `paletteuse=diff_mode=rectangle`, then `gifsicle -O3`) have one global palette, frames that cover only the changed rectangle, and a transparent index for the pixels that do not change. The player accepts:

- frames with a position and a transparent index;
- the disposal methods none, keep and background. The disposal "previous" needs a copy of the canvas: the player keeps the frame, as "keep", and `GET /` counts these frames;
- interlaced frames.

The player refuses a file with a local palette, a screen of another size than 240 x 240, or a frame out of the screen. On the computer, the frames of 12 GIF files of the marbre pipeline were identical to the frames of Pillow.

- The player needs approximately 105 KiB of RAM: the canvas, the decoder (crate `gif` 0.13, input buffer of 8 KiB and LZW tables), and the strip of the client. Thus the firmware stops the player before each network request, and starts it again at the first frame after the request.
- The frames follow a fixed schedule: the time of a frame comes from the planned time of the previous frame and its delay. A delay of less than 20 ms becomes 100 ms, as in the browsers. If the player is late by more than 250 ms, the schedule starts again.
- The file loops without end.
- The first frame on the display counts for the automatic validation, as a PNG image.
- The player shows the GIF file only on the server screen. After 3 errors of the server, the device shows the clock, as for a PNG image.

## Settings

The firmware keeps its settings in the NVS namespace `minicube`. It writes a key only if its value changes.

| Key | Contents | Default |
|-----|----------|---------|
| `wifi_ssid`, `wifi_pass` | Wi-Fi network | none |
| `server_url` | URL of the server, with the default port of its scheme (see [trmnl-protocol.md](trmnl-protocol.md#transport)) | none |
| `tz` | Time zone, POSIX format | `CET-1CEST,M3.5.0,M10.5.0/3` (Europe/Paris) |
| `ntp_server` | First NTP server | `pool.ntp.org` |
| `day_level`, `night_level` | Backlight level, 0 to 255 | 255, 20 |
| `night_start`, `night_end` | Night period, minutes after midnight | 22:00, 07:00 |
| `api_key`, `friendly_id` | Credentials of the server | From `/api/setup` |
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

marbre can also change the backlight settings: see [Backlight setting of marbre](#backlight-setting-of-marbre).

### Backlight setting of marbre

On the device page of marbre, the user can set the backlight: the day level, the night level and the night period. `docs/protocol.md` of marbre gives the contract.

1. The firmware sends the capability `backlight`, and its current backlight settings in the header `Backlight` of `/api/display`:

   ```text
   Backlight: day_level=255; night_level=20; night_start=22:00; night_end=07:00
   ```

   The header gives the applied settings. A `/config` change that waits for its 2 s is not in the header.
2. If the user saved a backlight setting in marbre, the response of `/api/display` has the field `backlight`:

   ```json
   "backlight": {"day_level": 255, "night_level": 20, "night_start": "22:00", "night_end": "07:00"}
   ```

3. The firmware checks the full object with the rules of `POST /config`. The 2 levels are JSON integers from 0 to 255. The 2 times are texts `HH:MM`. A level in a text (`"20"`) is not correct. The firmware ignores the other fields of the object.
4. If a value is missing or not correct, the firmware ignores all the object. The settings do not change, and `GET /` shows the error, line "Ignored server fields".
5. If the values of the object are the current values, the firmware does nothing.
6. If a value changes, the firmware writes only the changed keys to the NVS. Then it applies the new level at once. `GET /` shows the new values, line "Last settings change".

Without the field `backlight`, or with `null`, the backlight settings do not change. `POST /config` can then change them.

With the field, marbre wins. If `POST /config` changes the backlight settings, the device uses the new values until the next response of marbre. This response puts the values of marbre back.

### Setup access point

Touch the pad for 5 s, or send `POST /setup-ap?confirm=yes&open=1`. The access point `minicube-setup` opens beside the station, with WPA2 and a random password of 8 characters. The status screen shows the password and the URL (`http://192.168.71.1/setup`). The page `/setup` sends the Wi-Fi network and the server URL to `/config`.

The access point also opens without a touch, after 10 min without a station connection, and at the start if the settings have no Wi-Fi network or no server. It closes after 15 min, or after a correct change of the Wi-Fi network. It stays open while the settings have no Wi-Fi network or no server. While the access point is open, the station does not try to connect: a scan of the station changes the channel of the access point.

The access point is a separate Wi-Fi network. The device is the router and the DHCP server of this network, with the address `192.168.71.1` (default of `esp-idf-svc`). Thus the network of the home does not change the address.

### Configuration of a new device

The image has no Wi-Fi network and no server. A new device, or a device with an empty NVS, needs this procedure:

1. Install the image (see [Updates](#validation-and-updates)).
2. At the start, the device opens the access point `minicube-setup`. The status screen shows the password and the URL.
3. Connect a phone or a computer to the network `minicube-setup`, with the password of the screen.
4. Open `http://192.168.71.1/setup`.
5. Give the Wi-Fi network, the Wi-Fi password and the URL of the server. Then send the form.
6. Open the pairing of the device in marbre. The next `/api/setup` gives the API key.

An update keeps the NVS: the device keeps its Wi-Fi network and its server.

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
| `POST /cache?clear=yes` | Removes all the GIF files of the cache |

Version 0.2.0 also had `POST /panic`: it stopped the firmware with a panic, for the test of the safe mode. Version 0.2.1 does not have it.

This firmware has no `/flash` and no `/partitions.bin`: the flash contains the Wi-Fi password and the API key.

## Validation and updates

After an installation, the application is "pending verify". In this state, each restart and each power cut starts the previous firmware.

- **First installation** (from the official firmware): the client starts paused. Do the tests, start the client with `POST /client?confirm=yes&run=1`, and let the device run for 2 hours or more. Read `GET /` at regular intervals: the free heap and the heap minimums must stay stable. Then send `POST /validate?confirm=yes`. After the validation, the bootloader does not go back to the previous firmware any more.
- **Next versions**: the new version validates itself after 2 min, a station connection, a correct `/api/display`, an image on the display (a PNG image, or the first frame of a GIF file) and no error.
- If a new version with the automatic validation is not valid after 15 min, it marks itself as invalid: the bootloader starts the previous version. The firmware does this one time: if ESP-IDF refuses, the version continues and `GET /` gives the error. Before this time, a restart also starts the previous version.

Since version 0.3.0 (2026-11-22), the device has no official firmware: minicube 0.2.1 wrote 0.3.0 to app0 with `/ota`. The 2 application partitions hold 2 versions of minicube. There are 2 methods to install a version:

- **Update from the server** (normal method): see [Updates from the server](#updates-from-the-server).
- **`/ota` of minicube**: the image goes to the other partition.

  ```sh
  curl -sS -X POST --data-binary @work/firmware/minicube.bin -w '%{http_code} %{time_total}\n' 'http://<address>/ota?confirm=yes'
  ```

  A correct upload answers 200 with "Boot partition: app0. The device restarts." (or app1) after approximately 40 s.

To install the official firmware again, send its image from [GeekMagicClock/Cube-Max](https://github.com/GeekMagicClock/Cube-Max) to `/ota`. Its settings and its web pages were in LittleFS: the format of the GIF cache removed them, thus the official firmware starts without its Wi-Fi network.

### Updates from the server

The firmware page of marbre keeps the firmware images. On the device page, the user selects a target version. The firmware sends the capability `ota` only when the application is valid: ESP-IDF refuses an OTA update while the application is "pending verify".

1. `/api/display` gives `update_firmware: true`, `firmware_url`, `firmware_version`, `firmware_size` and `firmware_sha256`. If the version is the version of the firmware, the client does nothing.
2. The display shows "Firmware update" and the 2 versions. The player of the GIF files stops.
3. The client downloads the image on the connection of the API, and writes it to the other application partition during the download.
   - Before the first flash write, it compares the version of `esp_app_desc_t` in the image (offset 48) with `firmware_version`.
   - It compares the `Content-Length` with `firmware_size`.
   - Before `esp_ota_end`, it compares the SHA-256 of the image with `firmware_sha256`. If a check does not pass, `esp_ota_abort` stops the update, and the boot partition does not change.
4. The device restarts on the new version. The new version validates itself (see above), or goes back to the previous version.
5. After an error, the client does not try the same version again during 10 min. marbre also sends an update at most one time in 10 min, and stops after 3 attempts.
6. If a version went back to the previous version (no validation), the bootloader marks its partition as invalid. The previous version reads the version of this partition at the start, and does not install it again. If the partition has no complete image, for example after an update that did not complete, the firmware does not know the version. `/ota` can still install the rejected version.

`GET /` shows the result of the last update, line "Last firmware update". An ECDSA signature of the images comes in a later task.

### Image of the firmware

`minicube-tools firmware build minicube` makes `work/firmware/minicube.bin`. The image is general: the build does not give the Wi-Fi network of `work/device/http/.sys/config.json` to the minicube package. Thus marbre and a later CI can keep the image. The rescue and bench firmwares have no settings in the NVS: their build still gives the Wi-Fi network, and their images stay on the computer.

## Safe mode

The RTC record counts the abnormal restarts in a row: panic, watchdog, brownout, and a software restart that the firmware did not ask for. A power on, `/reboot`, `/ota` and the restart for a fragmented heap set the counter to 0. After 10 min of normal work, the counter goes back to 0.

After 3 abnormal restarts in a row, the firmware starts in the safe mode. This mode uses only the parts of the rescue firmware: the Wi-Fi network of the NVS, and an HTTP server with `/`, `/ota`, `/reboot` and `/boot-official`. It reads the Wi-Fi network of the NVS read only. If the NVS has no network, or if the station does not connect in 30 s, it opens the access point `minicube-rescue` (WPA2, password `minicube-rescue`, address `http://192.168.71.1/`). It does not write the NVS, and does not use the display, the touch pad or the client. Only `/reboot` and `/ota` stop the safe mode.

The safe mode cannot start before the validation: then a restart starts the previous firmware.

Test on the device (2026-11-20, version 0.2.0, after the validation): 3 times `POST /panic` gave the crash counter 1, then 2, then the safe mode. The safe mode answered `GET /` (free heap 186 KiB) and `404` for `/setup`. Then `/reboot` started the normal mode with the counter 0. If the safe mode does not answer, a power cut sets the counter to 0 and starts the normal mode. The Wi-Fi network of the NVS in the safe mode (version 0.3.0) has no test on the device.

## Trace of the start

The device has no serial access, and before the validation a fault starts the previous firmware. Thus the firmware writes a trace in its NVS namespace:

- `boot_stage`: the last step of the start (1 settings to 9 main loop), then 10 after 1 minute of work.
- `last_fault`: the text of a panic (panic hook) or of a fatal error.

The next start of minicube shows the trace in `GET /`, line "Previous start". An abort, a stack overflow or a watchdog reset skips the panic hook: then only the step tells where the start stopped.

## Memory and watchdog

- The client checks the free RAM before each TLS connection (40 KiB, a block of 18 KiB) and before the decoder. A failed Rust allocation stops the firmware, thus the check comes first.
- The GIF player checks the free RAM before it starts: approximately 105 KiB, a block of 16 KiB, and 16 KiB more for Wi-Fi and the HTTP server. If the RAM is not sufficient, the player tries again after 30 s, and `GET /` and `/api/log` give the error.
- If the GIF player is always late, the main loop blocks for one FreeRTOS tick at least each 500 ms: the idle task must run for the task watchdog.
- The main loop stops the GIF player before each request: the player and a TLS connection do not use the RAM at the same time.
- The client uses the TLS connection of the API for the image and for a firmware only if the file is on the same server: the connection keeps the API key in its headers.
- After the validation, if the largest free block stays less than 18 KiB during 3 cycles, the device restarts. This restart does not count as a crash.
- The main loop uses the task watchdog. Each network operation has a limit of 15 s (API) or 20 s (image, GIF file, firmware), and the client resets the watchdog between the operations.

## Measurements on the device

Installations 3, 4 and 5 of 2026-11-20, with a larapaper server (HTTPS) and 2 test recipes.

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

Versions 0.3.0 to 0.4.3 (2026-11-22), with a marbre 2026.11.3 server (HTTPS), and the animation of the playlist of the device: a GIF file of 759 620 bytes, 68 frames, 15 frames/s.

| Step | Smallest free internal RAM | Largest free block |
|------|----------------------------|--------------------|
| `/api/display` | 103.7 to 106.7 KiB | 108 KiB |
| GIF download into the cache | 89.4 KiB | 100 KiB |
| GIF player, after a frame | 59.4 to 65.4 KiB | 48 to 58 KiB |
| PNG image download and decode | 53.8 to 57.7 KiB | 54 to 56 KiB |

- Format of LittleFS at the first mount: 138 ms.
- GIF player, version 0.3.0: 63 ms for each frame (70 ms at most), 13.2 frames/s. The main loop woke up after the next FreeRTOS tick (10 ms) after each frame.
- GIF player, version 0.4.0 (fixed schedule of the frames): 62 ms for each frame (70 ms at most), 15.0 frames/s, the speed of the file.
- Smallest free stack: main task 9 148 bytes of 20 480, HTTP server 8 620 bytes of 12 288.
- `/ota` of minicube (1.6 MB image): 36 s to 40 s.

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
| 6 | Version 0.3.0 through `/ota` of 0.2.1: app0, thus the official firmware is gone. The Wi-Fi network and the server came from the NVS. Validation after 123 s with a PNG image, then the format of LittleFS. At the next request, marbre sent the GIF file: download into the cache, then the player at 13.2 frames/s. |
| 7 | Version 0.4.0 through `/ota` of 0.3.0 (app1). After the restart, the GIF file came from the cache, without a download, at 15.0 frames/s. The clock screen stopped the player, and the server screen started it again from the cache. |
| 8 | Update from marbre to 0.4.1: the device refused it, "the firmware response has no Content-Length", and wrote nothing. Correction: the size can come from `firmware_size`. |
| 9 | Version 0.4.2 (with the correction) through `/ota` of 0.4.0 (app0). Then update from marbre to 0.4.3: download, write to app1, restart, validation after 120 s. |
| 10 | Update from marbre to 0.4.4 (corrections of the review): write to app0 in 37 s, validation after 120 s. The result of 0.4.3 confirmed the cause of installation 8: the firmware response of marbre has `Transfer-Encoding: chunked` and no `Content-Length`. |
| Test of 2 hours | Version 0.4.3 with the GIF file on the display: 25 cycles in 7 353 s, 0 error, crash counter 0, 14.9 to 15.0 frames/s. Free heap during the GIF 67.5 KiB without change. Smallest free RAM after a GIF frame 59.4 KiB (stable after 30 min), largest free block 48 KiB at least (stable after 65 min). |

## Limits

- No device token: each device of the local network can install a firmware or change the settings. Use the firmware only on a network that you trust. A later task adds the token.
- No cache of the last PNG image: after a restart without the server, the device shows the clock.
- The firmware updates have a SHA-256 check, but no signature: an ECDSA signature comes in a later task.
- The GIF player does not apply the disposal "previous", and refuses the local palettes. The GIF files of marbre do not use them.
- No Monitor screen yet: a later task adds it.
