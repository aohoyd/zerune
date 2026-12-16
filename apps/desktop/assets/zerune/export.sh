#!/usr/bin/env bash
# Regenerate desktop assets on macOS with resvg, ImageMagick and iconutil.
# Ordinary builds use the checked-in exports and need none of these tools.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
resvg --width 1024 ../zerune.svg "$tmp/art.png"

# Full-bleed Linux icons also supply the Windows notification and tray images.
for size in 16 22 24 32 48 64 128 256 512; do
  magick "$tmp/art.png" -filter Lanczos -resize "${size}x${size}" -strip -depth 8 "PNG32:$size.png"
done
magick "$tmp/art.png" -define icon:auto-resize=256,128,96,64,48,40,32,24,20,16 icon.ico

# Match the 824 pt tile and soft shadow of packages/desktop/apps/desktop/assets/icon/build.py.
setdir="$tmp/zerune.iconset"
mkdir "$setdir"
magick "$tmp/art.png" -resize 824x824 -background none -gravity center -extent 1024x1024 \
  \( +clone -background black -shadow 35x12+0+0 +repage \) -gravity center -geometry +0+12 \
  -compose DstOver -composite -strip -depth 8 PNG32:icon-1024.png
for size in 16 32 128 256 512; do
  magick icon-1024.png -resize "$size" -strip "$setdir/icon_${size}x${size}.png"
  magick icon-1024.png -resize "$((size*2))" -strip "$setdir/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$setdir" -o icon.icns
