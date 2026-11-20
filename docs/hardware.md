# Hardware of the GeekMagic Cube-Max

This file gives the hardware facts that the firmware needs. Each fact has its source:

- **manual**: the GeekMagic user manual V3.3.40EN.
- **device**: the tests of the minicube firmware on the device, the reports of the rescue firmware and of the bench firmware, and the flash dump of 2026-11-20 (see [Flash dump](#flash-dump) and [performance.md](performance.md)).
- **community**: ESPHome configurations of the GeekMagic SmallTV Pro, another ESP32 model of GeekMagic (see [Community cross-check](#community-cross-check)).

## Summary

| Part | Value | Source |
|------|-------|--------|
| Processor | ESP32-D0WD (classic, Xtensa LX6, 2 cores), revision v3.1, eFuse package code 1 | manual, device |
| Flash | 8 MB (identifier `0x852017`), DIO, 80 MHz | device |
| PSRAM | None. The ESP32-D0WD package has no PSRAM, and the bench firmware found no external PSRAM. | device |
| RAM | Internal SRAM only. With Wi-Fi and an HTTP server, 149 KiB are free, and the largest free block is 108 KiB. | device |
| Display | 2.5 inch TFT, 240 x 240 pixels, ST7789 controller | manual, device |
| Button | 1 capacitive touch pad on the top of the case | manual, device |
| Power | 5 V DC, 1 A minimum | manual |

## Pins

The minicube firmware uses these pins. The test on the device (2026-11-20) confirmed the display, the backlight and the touch pad.

| Function | GPIO |
|----------|------|
| Display SPI clock (SCLK) | 18 |
| Display SPI data (MOSI) | 23 |
| SPI MISO (the display does not use it) | 19 |
| Display chip select (CS) | 15 |
| Display data/command (DC) | 2 |
| Display reset (RST) | 4 |
| Backlight (PWM) | 25 |
| Touch pad | 32 (touch channel T9) |

## Display

- Controller: ST7789, 240 x 240 pixels, column offset and row offset 0.
- SPI mode 3. The minicube firmware uses 40 MHz, the value of the community configurations.
- Test on the device (2026-11-20, firmware `minicube` with the mipidsi driver, SPI 40 MHz): the text is correct with a horizontal mirror. The colors are correct with the RGB order and without the color inversion. With the BGR order and the inversion, the colors were negative, and red and blue were swapped.

## Backlight

- LEDC, 5000 Hz, 8 bits.
- The backlight is on when the GPIO is low (inverted PWM). The test on the device (2026-11-20) confirms it: the level 20 gives a very dark screen, and the level 255 (GPIO always low) gives the maximum light.
- The levels 160 and 255 give almost the same light.
- The community configurations of the SmallTV Pro use GPIO 25 with `inverted: true`. This agrees with the test.

## Touch pad

- GPIO 32, touch channel T9.
- The firmware reads the touch pad once at startup, to calibrate it. The manual tells the user to not touch the pad at startup.
- The manual gives 3 events: a short click goes to the next screen, a double click goes to the previous screen, a long press opens or closes an application.
- Test on the device (2026-11-20): the value without a touch is approximately 1150. A threshold at 80 % of this value counts each touch correctly.
- Test of the minicube firmware 0.2.0 (2026-11-20): during a touch, the raw value falls to approximately 3. Thus a filter of the raw values sees the end of a touch late. The firmware uses 2 raw values in a row, read each 25 ms ([minicube-firmware.md](minicube-firmware.md#touch-pad)).

## Storage

- LittleFS on the partition with the label `spiffs`.
- Size of LittleFS: 3 866 624 bytes (`0x3B0000`).
- Partition table at `0x8000` (device):

| Label | Type | Subtype | Offset | Size |
|-------|------|---------|--------|------|
| `nvs` | data | nvs | `0x9000` | `0x5000` |
| `otadata` | data | ota | `0xE000` | `0x2000` |
| `app0` | app | ota_0 | `0x10000` | `0x220000` (2.125 MB) |
| `app1` | app | ota_1 | `0x230000` | `0x220000` (2.125 MB) |
| `spiffs` | data | spiffs (LittleFS) | `0x450000` | `0x3B0000` |

Since 2026-11-22 (minicube 0.3.0), the 2 application partitions hold minicube, and the partition `spiffs` holds the GIF cache of minicube. The minicube firmware formatted LittleFS after its validation: the settings and the web pages of the official firmware are no longer on the device. The flash dumps of `work/dumps/` keep them. The partition table does not change.

## Bootloader and security

- The bootloader at `0x1000` has a valid checksum and a valid hash. Its header gives 8 MB, DIO, 80 MHz.
- The bootloader has the rollback option. Evidence: after an update by `/update`, the rescue firmware started in the OTA state "pending verify". After a restart, the bootloader started the official firmware again.
- Flash encryption: off. Secure boot: off (eFuses `ABS_DONE_0` and `ABS_DONE_1` are 0).
- Thus a firmware that is not signed can start, and a flash dump is readable.

## Flash dump

- The rescue firmware read the full flash 2 times over Wi-Fi on 2026-11-20. The 2 copies have the same SHA-256.
- The copies are in `work/dumps/` (not in git). They contain the Wi-Fi password.

## Open points

1. Serial access: the USB-C connector gives power only (no USB device on the computer). The UART pads on the board are not known.
2. Cause of the mirror: the display needs a horizontal mirror, but the reason is not known (for example a reflection in the case).

## Community cross-check

The Home Assistant community thread ["Installing ESPhome on GEEKMAGIC Smart Weather Clock (smalltv/pro)"](https://community.home-assistant.io/t/installing-esphome-on-geekmagic-smart-weather-clock-smalltv-pro/618029) has ESPHome configurations for the SmallTV Pro (ESP32). The SmallTV Pro is a different product, so these values are a cross-check only. The configurations of posts 129, 131, 139 and 292 give these values:

| Setting | SmallTV Pro (community) | Cube-Max (minicube) |
|---------|-------------------------|---------------------|
| SPI clock | GPIO 18 | GPIO 18 |
| SPI data | GPIO 23 | GPIO 23 |
| Chip select | not used | GPIO 15 |
| DC | GPIO 2 | GPIO 2 |
| Reset | GPIO 4 | GPIO 4 |
| Display | `st7789v`, `spi_mode: MODE3`, `invert_colors: true`, 40 MHz | ST7789, SPI mode 3, no inversion, RGB order, 40 MHz |
| Backlight | LEDC on GPIO 25, `inverted: true` | LEDC on GPIO 25, inverted |
| Touch | `esp32_touch` on GPIO 32, threshold 1250 to 1500 | touch pad on GPIO 32, threshold at 80 % of the value without a touch |
