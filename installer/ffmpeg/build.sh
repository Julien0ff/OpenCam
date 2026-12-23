#!/usr/bin/env bash
# Compile un ffmpeg réduit au décodage H.264 pour la version Windows d'OpenCam (licence LGPL 2.1+).
#   ./build.sh dossier-de-sortie      (demande mingw-w64 et nasm)
# Le dossier reçoit opencam-ffmpeg.exe, sa licence et le code source d'origine.
set -euo pipefail

VERSION=9.0.3
SHA256=ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da

out=$(mkdir -p "$1" && cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

curl -fsSLO "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
echo "$SHA256  ffmpeg-$VERSION.tar.xz" | sha256sum -c -
tar -xf "ffmpeg-$VERSION.tar.xz"
cd "ffmpeg-$VERSION"

./configure \
    --arch=x86_64 --target-os=mingw32 --cross-prefix=x86_64-w64-mingw32- --enable-cross-compile \
    --pkg-config=false --extra-ldflags=-static --extra-version=opencam \
    --disable-everything --disable-autodetect --disable-network --disable-doc --disable-debug \
    --disable-ffplay --disable-ffprobe --disable-avdevice \
    --enable-w32threads --enable-d3d11va --enable-dxva2 \
    --enable-decoder=h264 --enable-parser=h264 --enable-demuxer=ivf \
    --enable-hwaccel=h264_d3d11va,h264_d3d11va2,h264_dxva2 \
    --enable-encoder=rawvideo,wrapped_avframe --enable-muxer=rawvideo --enable-protocol=pipe \
    --enable-filter=hwdownload,format,scale,null,copy \
    || { tail -30 ffbuild/config.log; exit 1; }
make -j"$(nproc)" ffmpeg.exe

x86_64-w64-mingw32-strip -o "$out/opencam-ffmpeg.exe" ffmpeg.exe 2>/dev/null || cp ffmpeg.exe "$out/opencam-ffmpeg.exe"
cp COPYING.LGPLv2.1 "$out/LICENSE-FFmpeg.txt"
cp "../ffmpeg-$VERSION.tar.xz" "$out/"
