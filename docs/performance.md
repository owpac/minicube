# Performance of the Cube-Max

This file gives the limits of the device that the content server needs: PSRAM, free RAM, download speed over Wi-Fi, and the time to decode and show an image or an animation. The bench firmware (`firmware/bench/`) did the measures on the device.

The measures help to select one of the 2 paths of the content server (see [features.md](features.md), section "New features"):

- **Path A**: a TRMNL client and a larapaper server. The device gets one still image (PNG) at a fixed interval.
- **Path B**: a minicube protocol. The device also gets animations: GIF files and MJPEG video.

## Decision thresholds

These thresholds were written before the measures.

| Id | Path | Condition |
|----|------|-----------|
| A1 | A | The download of a 240 x 240 PNG image of 120 KB takes less than 2 s. |
| A2 | A | The decode and the display of a 240 x 240 PNG image take less than 1 s. |
| B1 | B | A 240 x 240 GIF with full photo frames plays at 10 frames/s or more (decode and display, file in RAM). |
| B2 | B | A 240 x 240 MJPEG stream plays at 15 frames/s or more over Wi-Fi, end to end. |
| B3 | B | The device keeps a GIF of 2 MB in RAM, or plays it from the stream at 10 frames/s or more. |

Decision rule:

- If B1, B2 and B3 pass, the recommendation is B. Path B also shows the still images of path A.
- If one of B1, B2 or B3 does not pass, the recommendation is A.
