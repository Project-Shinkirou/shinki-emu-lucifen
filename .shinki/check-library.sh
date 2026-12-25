#!/usr/bin/env bash
set -euo pipefail
CORE_ARTIFACT=core-artifact
CORE_BUILD_INPUT=core-build-input
if [[ "$CORE_TARGET" == *-apple-darwin ]]; then
  python -B -m zipfile -e "$CORE_ARTIFACT"/*.zip "$CORE_BUILD_INPUT/staged"
  dylib="$CORE_BUILD_INPUT/staged/libshinki_emu_lucifen.dylib"
  codesign --verify --strict "$dylib"
  test "$(otool -D "$dylib" | tail -n 1)" = '@rpath/libshinki_emu_lucifen.dylib'
  xcrun vtool -show-build "$dylib" | awk '$1 == "minos" {print $2}' | grep -Fx '14.2'
  xcrun nm -gUj "$dylib" | grep -x '_shinki_emu_query'
else
  python -B -m zipfile -e "$CORE_ARTIFACT"/*.zip "$CORE_BUILD_INPUT/staged"
  so="$CORE_BUILD_INPUT/staged/libshinki_emu_lucifen.so"
  readelf="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
  "$readelf" -lW "$so" | python -c 'import sys; load = [int(line.split()[-1], 16) for line in sys.stdin if line.lstrip().startswith("LOAD ")]; sys.exit(0 if load and min(load) >= 0x4000 else "Android core LOAD alignment must be at least 16 KiB")'
  "$readelf" --dyn-syms -W "$so" | awk '$4 == "FUNC" && $5 == "GLOBAL" && $7 != "UND" && $8 == "shinki_emu_query" { found = 1 } END { exit !found }'
  dynamic=$("$readelf" -dW "$so")
  if grep -E '\(NEEDED\).*\[lib(av(codec|device|filter|format|util)|sw(resample|scale))\.so' <<< "$dynamic"; then
    echo 'Android core must not import FFmpeg libraries.' >&2
    exit 1
  fi
fi
