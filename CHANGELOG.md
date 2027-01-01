# Changelog

The changes of each release of minicube. The workflow release-pr writes this file.

## [v2027.1.1](https://github.com/owpac/minicube/releases/tag/2027.1.1)

### Features

- **minicube:** add the transport details, the uptime and the Wi-Fi disconnections to the log ([#15](https://github.com/owpac/minicube/pull/15))

### Build and CI

- **deps:** bump the actions group across 2 directories with 1 update ([#17](https://github.com/owpac/minicube/pull/17))
- merge the security updates of Dependabot with owpac/actions 2026.12.6 ([#18](https://github.com/owpac/minicube/pull/18))

## [v2026.12.2](https://github.com/owpac/minicube/releases/tag/2026.12.2)

### Features

- **minicube:** apply the backlight setting of marbre ([#14](https://github.com/owpac/minicube/pull/14))

### Bug fixes

- read the candidate artifact of owpac/actions, and run the CI in each pull request ([#4](https://github.com/owpac/minicube/pull/4))

### Build and CI

- **deps:** bump the actions group across 2 directories with 2 updates ([#2](https://github.com/owpac/minicube/pull/2))
- examine the dependencies each week, with a group for owpac ([#6](https://github.com/owpac/minicube/pull/6))
- **deps:** bump the owpac group across 1 directory with 3 updates ([#7](https://github.com/owpac/minicube/pull/7))
- **deps:** bump the actions group across 2 directories with 1 update ([#8](https://github.com/owpac/minicube/pull/8))
- **release:** push the tag with a token of the App ([#9](https://github.com/owpac/minicube/pull/9))
- **deps:** bump the owpac group across 1 directory with 3 updates ([#10](https://github.com/owpac/minicube/pull/10))
- **deps:** bump esptool from 5.6.0 to 5.7.0 in /tools in the uv group ([#12](https://github.com/owpac/minicube/pull/12))
- **deps:** bump the actions group across 2 directories with 2 updates ([#13](https://github.com/owpac/minicube/pull/13))

## [v2026.12.1](https://github.com/owpac/minicube/releases/tag/2026.12.1)

### Features

- **tools:** add minicube-tools
- **tools:** add the commands to install Rust and to build the rescue firmware
- **rescue:** add the rescue firmware
- **device:** let an application add its name, report and endpoints to the shared server
- **tools:** build each firmware package with one command
- **minicube:** add the minicube firmware that shows text on the display
- **bench:** add the bench firmware that measures the limits of the device
- **bench:** decode PNG as a stream with a window of 32 KiB
- **logic:** add the logic crate of the minicube firmware
- **device:** make the Wi-Fi and the HTTP server of the device library configurable
- **minicube:** write the minicube firmware as a TRMNL client for larapaper
- **minicube:** keep a trace of the start in the NVS
- **tools:** build the minicube image without the Wi-Fi network of the device
- **logic:** compose the frames of a GIF file in a canvas of palette indexes
- **Breaking:** **minicube:** give the safe mode the Wi-Fi network of the NVS, and remove the default server
- **minicube:** play the GIF files of marbre from a cache in LittleFS
- **minicube:** show the RAM error of the GIF player in the report and in the log
- **minicube:** install the firmware updates of marbre
- **minicube:** send the device profile headers to marbre
- **tools:** install the Rust toolchain on Linux x86_64
- **tools:** test a release candidate on the device

### Bug fixes

- **tools:** correct the findings of the code review
- **rescue:** keep the HTTP server active during the restart delay
- **minicube:** read the Wi-Fi state before the lock of the shared state
- **minicube:** use the display and backlight settings that the device test confirmed
- **bench:** correct the MJPEG stream split and the clippy points
- **bench:** make the results more exact
- **bench:** correct the findings of the review of the bench
- **minicube:** correct the findings of the review of the minicube client
- **minicube:** start SNTP after the network, and watch the start of the client
- **device:** stop the Wi-Fi driver before a change of the station network
- **minicube:** detect the end of a touch faster, for the double click
- **minicube:** correct the findings of the second review, and prepare 0.2.1
- **minicube:** keep the speed of the GIF file with a fixed schedule of the frames
- **minicube:** accept a firmware response without Content-Length
- **minicube:** correct the findings of the review of the GIF files and of the updates
- correct the findings of the review of the release test

### Refactoring

- **device:** move the shared code of the rescue firmware to a library crate
- **device:** move the PNG decoder and the heap functions to the device library
- **Breaking:** **tools:** remove the Ghidra commands and their downloads

### Documentation

- add the hardware facts and the protocol of the Monitor screen
- document the rescue firmware
- correct the disk space of the Rust tools in the README
- add the results of the flash dump of the device
- document the minicube firmware
- **bench:** write the decision thresholds before the measures
- record the limits of the device and recommend still images
- write two sentences of the results in simplified technical language
- document the minicube firmware 0.2.0 and its tests on the device
- document version 0.2.1 and the test of 2 hours before the validation
- document the validation, the safe mode test and the update to 0.2.1
- document the GIF files, the updates from marbre and the general image
- document the test of 2 hours of minicube 0.4.3 with a GIF file
- document the update from marbre to 0.4.4
- keep only the hardware facts and the protocols of the device
- **firmware:** describe the device in the comments
- describe the TRMNL protocol that minicube uses
- give the supported hardware in the README
- describe the releases, the CI and the commit messages
- describe minicube as an ESP32 firmware for the TRMNL protocol

### Build and CI

- pin rustup-init, espup and ldproxy in the downloads
- **tools:** give a package its own ESP-IDF settings and target folder
- keep the std of the other firmwares out of the bench overrides
- **tools:** give the minicube firmware its own ESP-IDF settings
- **minicube:** add the LittleFS component to the minicube firmware
- add the quick checks and the build action of the firmware
- build the firmware in the CI
- release the firmware with owpac/actions
- update the dependencies with Dependabot

### Other

- add the project files of minicube
- keep the temporary files in the repository
- **release:** prepare minicube 0.3.0
- **release:** prepare minicube 0.4.0
- **release:** prepare minicube 0.4.1 for the test of the update from marbre
- **release:** prepare minicube 0.4.2
- **release:** prepare minicube 0.4.3
- **release:** prepare minicube 0.4.4
- license minicube under the GPL-3.0-or-later
- Merge pull request #1 from owpac/ci/releases
