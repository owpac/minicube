#!/bin/sh
# Makes the test files of the bench firmware in work/bench/.
#
# Run this script in the root folder of the repository, on macOS. It
# needs ffmpeg, sips (macOS) and the uv of mise. The source photo is a
# user picture of macOS: /Library/User Pictures/Animals/Zebra.heic.
# docs/performance.md tells how to serve the files and use them.
set -eu

bench=work/bench
source_folder=work/bench-source
mkdir -p "$bench" "$source_folder"

ffmpeg_quiet() {
    ffmpeg -hide_banner -loglevel error -y "$@"
}

# 1 MiB of random data: the network cannot compress it.
head -c 1048576 /dev/urandom > "$bench/random-1m.bin"

# Photo: 240 x 240 pixels, much detail (worst case for PNG and JPEG).
sips -s format png "/Library/User Pictures/Animals/Zebra.heic" \
    --out "$source_folder/zebra-512.png" > /dev/null
ffmpeg_quiet -i "$source_folder/zebra-512.png" \
    -vf scale=240:240:flags=lanczos -pix_fmt rgb24 "$bench/photo-240.png"
# Baseline JPEG: the ROM decoder TJpgDec R0.01 cannot decode a
# progressive JPEG. 4:2:0 gives MCUs of 16 x 16 pixels, 4:4:4 gives
# MCUs of 8 x 8 pixels.
ffmpeg_quiet -i "$bench/photo-240.png" -q:v 3 -pix_fmt yuvj420p \
    "$bench/photo-240.jpg"
# ffmpeg writes 4:4:4 with the sampling factor 1x2 for each component.
# TJpgDec R0.01 refuses it. Pillow writes the factor 1x1.
mise exec -- uv run --no-project --with pillow==12.0.0 python -c \
    "import sys; from PIL import Image; Image.open(sys.argv[1]).save(sys.argv[2], quality=90, subsampling=0)" \
    "$bench/photo-240.png" "$bench/photo-240-444.jpg"

# Dashboard: flat colors and text, as a server like larapaper makes
# for a TRMNL device.
mise exec -- uv run --no-project --with pillow==12.0.0 python - \
    "$bench/dashboard-240.png" <<'EOF'
import sys

from PIL import Image, ImageDraw, ImageFont

image = Image.new("RGB", (240, 240), (245, 245, 240))
draw = ImageDraw.Draw(image)
font = ImageFont.load_default(size=16)
large_font = ImageFont.load_default(size=40)
draw.rectangle((0, 0, 239, 34), fill=(30, 60, 110))
draw.text((8, 8), "Thursday 20 November", font=font, fill="white")
draw.text((8, 44), "14:35", font=large_font, fill=(20, 20, 20))
draw.text((140, 58), "12 °C", font=font, fill=(200, 80, 30))
for index, height in enumerate((40, 65, 30, 80, 55, 70, 45)):
    left = 12 + index * 31
    draw.rectangle((left, 200 - height, left + 20, 200), fill=(60, 140, 90))
draw.line((8, 201, 232, 201), fill=(20, 20, 20), width=2)
draw.text((8, 210), "CPU 23 %   RAM 61 %", font=font, fill=(20, 20, 20))
image.save(sys.argv[1], optimize=True)
EOF

# Animation: 45 frames (3 s at 15 frames/s) of a zoom on the photo.
# Each pixel changes in each frame, as in a video.
zoom="zoompan=z='1+0.5*on/45':x='iw/2-iw/zoom/2':y='ih/2-ih/zoom/2'"
zoom="$zoom:d=45:s=240x240:fps=15"
# GIF with full frames: one global palette, no transparency, no crop
# of the frames.
ffmpeg_quiet -i "$source_folder/zebra-512.png" \
    -filter_complex "[0]$zoom,split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=bayer:bayer_scale=3:diff_mode=none:new=0" \
    -gifflags -offsetting-transdiff -loop 0 "$bench/zoom-240.gif"
# Flat GIF: the test pattern testsrc2 of ffmpeg (flat colors and
# moving shapes), 45 frames, without dithering. It is smaller.
ffmpeg_quiet -f lavfi -i "testsrc2=size=240x240:rate=15:duration=3" \
    -filter_complex "[0]split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=none:new=0" \
    -gifflags -offsetting-transdiff -loop 0 "$bench/flat-240.gif"
# MJPEG: baseline JPEG images one after the other.
ffmpeg_quiet -i "$source_folder/zebra-512.png" -vf "$zoom" \
    -pix_fmt yuvj420p -q:v 5 -f mjpeg "$bench/zoom-240.mjpeg"

# Short files for the tests from RAM. The device has no PSRAM: a file
# in RAM must leave the memory of the decoder and 48 KiB for Wi-Fi.
ffmpeg_quiet -f lavfi -i "testsrc2=size=240x240:rate=15:duration=3" \
    -frames:v 4 \
    -filter_complex "[0]split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=none:new=0" \
    -gifflags -offsetting-transdiff -loop 0 "$bench/flat-240-short.gif"
ffmpeg_quiet -i "$source_folder/zebra-512.png" -vf "$zoom" -frames:v 5 \
    -pix_fmt yuvj420p -q:v 5 -f mjpeg "$bench/zoom-240-short.mjpeg"

ls -l "$bench"
