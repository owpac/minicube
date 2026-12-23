# TRMNL protocol

minicube gets its images from a server with the TRMNL BYOS protocol ("bring your own server"). The protocol comes from the TRMNL e-paper devices. minicube also uses extensions of the protocol: GIF files, firmware updates, a device profile and the backlight setting. The server marbre gives these extensions. A server with only the base protocol, for example larapaper, gives PNG images only.

This file gives the messages that minicube sends and reads. [minicube-firmware.md](minicube-firmware.md#trmnl-client) gives the behavior of the client: the cycle, the errors, the cache and the updates.

Sources: the API client of `trmnl-firmware` 1.8.20, and the tests of minicube with larapaper 0.48.0 and with marbre.

## Transport

- The client uses HTTPS or HTTP. The URL of the server is a setting of the device (`server_url`).
- The URL must use the default port of its scheme: 443 for `https://`, 80 for `http://`. The HTTP client of ESP-IDF sends the `Host` header without the port.
- The image and the firmware have the same host as the API. Thus the client uses the TLS connection of `/api/display` again for them.
- A JSON response must have 4096 bytes or less.
- The client sends at most one `/api/display` request in 5 s.

## `GET /api/setup`

The device sends this request when it has no API key.

| Header | Value |
|--------|-------|
| `ID` | The MAC address of the device. |
| `model-id` | `minicube`. A server can select the model of the device with this value when it creates the device. |

The device also sends the headers of the [extensions](#headers-of-the-extensions), except `Device-Status` and `Backlight`.

```json
{"status": 200, "api_key": "<key>", "friendly_id": "<6 characters>",
 "image_url": "<URL>", "message": "<text>"}
```

- The device keeps `api_key` and `friendly_id` in its NVS.
- HTTP 404 with a JSON body that has `message`: the server does not know the device. A server creates a device only when its pairing is open. The device sends the request again after 60 s.

## `GET /api/display`

The device sends this request at each refresh.

| Header | Value |
|--------|-------|
| `ID` | The MAC address of the device. |
| `Access-Token` | The `api_key` of `/api/setup`. |
| `FW-Version` | The version of the firmware. |
| `Model` | `minicube`. |
| `Width`, `Height` | `240`. |
| `RSSI` | The signal of the Wi-Fi network, in dBm. |
| `Refresh-Rate` | The current time between 2 requests, in seconds. |
| `Update-Source` | The cause of the request: `powercycle` (the first request after the start), `timer` or `button`. |
| `Reset-Reason` | The cause of the last start, from ESP-IDF, for example `ESP_RST_POWERON`. |

The device also sends the headers of the [extensions](#headers-of-the-extensions).

```json
{"status": 0, "image_url": "<URL>", "filename": "<name>", "refresh_rate": 60,
 "reset_firmware": false, "update_firmware": false, "firmware_url": null,
 "image_url_timeout": 20}
```

| Field | Use in minicube |
|-------|-----------------|
| `status` | 0: correct. |
| `image_url` | The URL of the image, or `null`. |
| `filename` | The name of the image. The name stays the same while the image does not change. The device does not download the same name again. |
| `refresh_rate` | The time to the next request, in seconds. minicube keeps a value from 15 s to 3600 s. Without a value, it uses 900 s. |
| `image_url_timeout` | The time limit of each network operation of the image download, in seconds. minicube uses 20 s or less. |
| `update_firmware`, `firmware_url` | A firmware update: see [Firmware update](#firmware-update). |
| `reset_firmware` | minicube ignores this field, and writes it in its log. |
| `special_function` | minicube ignores this field. |

The extensions add these fields:

| Field | Value |
|-------|-------|
| `image_type` | `image/gif` for a GIF file. With another value, or without the field, the image is a PNG file. |
| `image_size` | The size of the image, in bytes. |
| `image_sha256` | The SHA-256 of the image, in hexadecimal. A GIF file needs it: it is the key of the cache and the check of the download. |
| `firmware_version`, `firmware_size`, `firmware_sha256` | The version, the size and the SHA-256 of a firmware update. |
| `backlight` | The backlight setting of the device page of marbre. See [Backlight setting](#backlight-setting). |

HTTP 404 with a JSON body that has `message`: the server does not know the API key. The device keeps its API key, and the next cycle sends `/api/setup` first.

## Image download

The device sends `GET <image_url>` on the same connection.

- A PNG image has 240 x 240 pixels and 262 144 bytes or less. The device decodes it during the download.
- A GIF file (extension `gif`) has 240 x 240 pixels and a size of `Max-Animation-Bytes` or less. The device keeps it in its cache. [minicube-firmware.md](minicube-firmware.md#gif-files) gives the rules of the GIF files.

## `POST /api/log`

The device sends its log on the open connection, after a correct `/api/display`. The body has the errors since the last request, and the speed of the GIF files:

```json
{"logs": [{"created_at": 1795170800, "id": 1, "message": "<text>",
  "level": "error", "source_path": "<file>", "source_line": 42,
  "wifi_signal": -55, "wifi_status": "connected", "refresh_rate": 60,
  "firmware_version": "<version>", "wake_reason": "timer",
  "free_heap_size": 98000, "max_alloc_size": 54000}]}
```

- `created_at` is a Unix time, or 0 if the device has no time.
- The server answers `{"status": 200}`.

## Firmware update

The firmware update is an extension. The device asks for it with the capability `ota`. When the server has a new version for the device, `/api/display` gives:

```json
{"update_firmware": true, "firmware_url": "<URL>",
 "firmware_version": "<version>", "firmware_size": 1617920,
 "firmware_sha256": "<64 hexadecimal characters>"}
```

- The device compares `firmware_version` with the version in the image, before the first write to the flash. It compares the SHA-256 before the end of the update.
- Without a correct `firmware_url`, `firmware_version` or `firmware_sha256`, the device ignores the update. Thus a server with only the base protocol cannot update minicube.
- [minicube-firmware.md](minicube-firmware.md#updates-from-the-server) gives the steps of the update and the validation of the new version.

## Backlight setting

The backlight setting is an extension. The device asks for it with the capability `backlight`, and sends its current settings in the header `Backlight`. If the user saved a backlight setting in marbre, `/api/display` gives:

```json
{"backlight": {"day_level": 255, "night_level": 20,
 "night_start": "22:00", "night_end": "07:00"}}
```

- The levels are integers from 0 to 255. The times have the format `HH:MM`, in the time zone of the device.
- If a value is missing or not correct, the device ignores all the object.
- Without the field, the device keeps its settings.
- [minicube-firmware.md](minicube-firmware.md#backlight-setting-of-marbre) gives the rules.

## Headers of the extensions

| Header | Value |
|--------|-------|
| `Capabilities` | The extensions of the device: `gif`, `ota` and `backlight`. |
| `Max-Image-Bytes` | The largest PNG file, in bytes. |
| `Max-Animation-Bytes` | The largest GIF file, in bytes. |
| `Max-Firmware-Bytes` | The largest firmware image, in bytes. |
| `Animation-Stats` | The measured speed of the last loop of a GIF file. |
| `Model-Name` | `Minicube`: the name of the model. |
| `Color-Mode` | `rgb`: the screen shows colors. |
| `Device-Status` | The memory and the application partitions of the device. Only with `/api/display`. |
| `Backlight` | The backlight settings of the device. Only with `/api/display`. |

[minicube-firmware.md](minicube-firmware.md#headers-of-the-extensions) gives the values and the format of each header.
