#!/usr/bin/env bash
# Build the smallest libavcodec GazeDeck can use for scene-video decode, with the
# one configure switch stock builds lack: --enable-gray.
#
# What comes out: avcodec-63.dll + avutil-61.dll (Windows), the matching
# .so pair (Linux) or libavcodec.63.dylib + libavutil.61.dylib (macOS), ~3 MB
# together, containing the h264 decoder and parser and nothing else — no
# muxers, no other codecs, no network, no external libs. Drop them into
# ffmpeg/ (the default GAZEDECK_FFMPEG_DIR for `cargo run`/`cargo
# test`/`npm run tauri dev`, see .cargo/config.toml), or beside an installed
# gazedeck executable. On macOS the shipping decoder is VideoToolbox; the pair is
# for `decode_bench`, which measures libavcodec beside it.
#
# Why --enable-gray matters: detection reads the luma plane only, and in 4:2:0
# H.264 luma never depends on chroma, so libavcodec's h264 decoder can skip
# chroma motion compensation, intra prediction, IDCT and deblocking under
# AV_CODEC_FLAG_GRAY — but only when compiled with CONFIG_GRAY, which is off
# by default and in every distributed build. GazeDeck sets the flag regardless
# and reports in the footer (`scene_decoder_detail`) whether it took effect.
#
# Toolchain (Windows): a MinGW-w64 gcc (Strawberry Perl's C:\Strawberry\c\bin
# works, as does MSYS2's mingw64), GNU make, nasm, run from Git Bash or an
# MSYS2 shell. No MSVC needed — the DLL is C ABI and loads into the MSVC-built
# gazedeck the same as any FFmpeg distribution build. Linux: gcc, make, nasm.
# macOS: the Xcode Command Line Tools (clang, make); no nasm — FFmpeg's
# aarch64 kernels are GNU-syntax assembly that clang assembles itself.
#
#   tools/ffmpeg-min/build.sh [ffmpeg-version] [output-dir]
#
# Defaults: FFmpeg 9.0.1 (libavcodec 63, the newest major devices/libav.rs
# accepts; check VERIFIED_LAVC_MAJORS before changing), output to
# ffmpeg/. Downloads the release tarball from ffmpeg.org into a
# temporary directory and builds in-tree. About two minutes on 20 cores.
#
# Licence: the result is LGPL 2.1+ (no --enable-gpl), compatible with GazeDeck's
# GPL-3. Distributing the binaries means offering their source; this script
# and the version it names are that offer.

set -euo pipefail

VERSION="${1:-9.0.1}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${2:-$HERE/../../ffmpeg}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"

echo "== fetching ffmpeg-$VERSION"
curl -fsSL -o src.tar.xz "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
tar -xJf src.tar.xz
cd "ffmpeg-$VERSION"

# FFmpeg's configure writes and executes test programs under TMPDIR. On Git
# Bash the inherited TMPDIR is a Windows path it cannot use; /tmp is fine.
export TMPDIR=/tmp

PREFIX="$WORK/prefix"
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    # A Windows-style prefix: `make install` runs a native make.
    PREFIX="$(cygpath -m "$PREFIX")"
    # Win32 threads, not winpthreads: libavcodec needs *a* threading layer
    # for its global-init locks (two device pipelines may open decoders at
    # once) and w32threads keeps the DLL free of libwinpthread-1.dll. GazeDeck
    # decodes with threads=1 either way.
    PLATFORM=(--target-os=mingw32 --arch=x86_64 --cc=gcc --enable-w32threads --disable-pthreads)
    MAKE=${MAKE:-$(command -v gmake || command -v make)}
    ;;
  Darwin*)
    # The install name is the path dyld resolves libavcodec's dependency on
    # libavutil through, and the default is the (temporary) prefix. Relative
    # to the loading library instead, so the pair works from any directory
    # GazeDeck finds it in. Set at link time: `install_name_tool` afterwards
    # would break the ad-hoc signature arm64 dylibs must carry.
    PLATFORM=(--install-name-dir=@loader_path)
    MAKE=${MAKE:-make}
    ;;
  *)
    PLATFORM=()
    MAKE=${MAKE:-make}
    ;;
esac

echo "== configuring (h264 decoder + parser, gray, shared)"
./configure \
  --prefix="$PREFIX" \
  "${PLATFORM[@]}" \
  --enable-shared --disable-static \
  --disable-all \
  --enable-avcodec \
  --enable-decoder=h264 \
  --enable-parser=h264 \
  --enable-gray \
  --disable-programs --disable-doc --disable-debug \
  --disable-autodetect --disable-network \
  --disable-iconv --disable-zlib --disable-bzlib --disable-lzma \
  > configure.log 2>&1 || { tail -20 configure.log; exit 1; }
grep -q '^#define CONFIG_GRAY 1' config.h || { echo "CONFIG_GRAY is not set; refusing to build a library that ignores the gray flag"; exit 1; }
grep -q '^#define HAVE_THREADS 1' config.h || { echo "no threading layer; libavcodec's global init would be unlocked"; exit 1; }

echo "== building"
"$MAKE" -j"$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)" > build.log 2>&1 || { tail -30 build.log; exit 1; }
"$MAKE" install > install.log 2>&1

echo "== installing to $OUT"
# The runtime libraries only; import libraries and headers are build-time
# artefacts GazeDeck does not use (it resolves symbols at run time).
find "$WORK/prefix" \( -name 'avcodec-*.dll' -o -name 'avutil-*.dll' -o -name 'libavcodec.so.*' -o -name 'libavutil.so.*' \) -type f -exec cp -v {} "$OUT"/ \;
# macOS installs libavcodec.63.1.101.dylib with libavcodec.63.dylib as a
# symlink; GazeDeck opens the major-only name, so copy that one, dereferenced.
for lib in "$WORK/prefix/lib"/libavcodec.[0-9]*.dylib "$WORK/prefix/lib"/libavutil.[0-9]*.dylib; do
  [ -L "$lib" ] && cp -L -v "$lib" "$OUT"/
done
ls -la "$OUT"
echo "done — GazeDeck will report 'gray on' in scene_decoder_detail when it loads these"
