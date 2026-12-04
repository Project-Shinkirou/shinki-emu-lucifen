#!/usr/bin/env bash
# Relink Lucifen with a changed FFmpeg port from the staged ZIP alone.
set -euo pipefail

root=$(mktemp -d "${RUNNER_TEMP:?}/lucifen-relink.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
python -B -m zipfile -e "$1" "$root/package"
materials="$root/package/licenses/ffmpeg-source"
mkdir "$root/overlay"
for source in core ffmpeg-provider corekit; do
  tar -xzf "$materials/$source-source.tar.gz" -C "$root"
done
tar -xzf "$materials/vcpkg-ffmpeg-port.tar.gz" -C "$root/overlay"

# Match the recipient recipe: patch the locked Git provider with the packaged
# checkout and add the modified historical port to its vcpkg configuration.
python -B - "$root" <<'PY'
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
with (root / "Core/Cargo.toml").open("a", encoding="utf-8") as stream:
    stream.write('''
[patch."https://github.com/Project-Shinkirou/ShinkiEMU"]
shinki-emu-ffmpeg = { path = "../ShinkiEMU/Source/Native/shinki-emu-ffmpeg" }
''')
# CoreKit also has a path package named shinki-emu-build at 0.1.0.
# Give the local copy a distinct lockfile identity without changing its code.
builder = root / "ShinkiEMU/Source/Tools/shinki-emu-build/Cargo.toml"
text = builder.read_text(encoding="utf-8")
identity = 'version = "0.1.0"\n'
if text.count(identity) != 1:
    raise SystemExit("Cannot distinguish the local ShinkiEMU native builder")
builder.write_text(text.replace(identity, 'version = "0.1.0+ffmpeg-relink"\n'), encoding="utf-8")
config = root / "ShinkiEMU/build/vcpkg/ffmpeg/vcpkg-configuration.json"
config.write_text(json.dumps({"overlay-ports": [str(root / "overlay")]}), encoding="utf-8")
port = root / "overlay/ffmpeg/portfile.cmake"
text = port.read_text(encoding="utf-8")
anchor = "        0044-fix-vulkan-debug-callback-abi.patch\n"
if text.count(anchor) != 1:
    raise SystemExit("Cannot add the relink patch to the pinned FFmpeg port")
port.write_text(text.replace(anchor, anchor + "        relink-test.patch\n"), encoding="utf-8")
PY
cat > "$root/overlay/ffmpeg/relink-test.patch" <<'PATCH'
diff --git a/libavutil/error.c b/libavutil/error.c
--- a/libavutil/error.c
+++ b/libavutil/error.c
@@ -43,3 +43,3 @@
     { ERROR_TAG(INPUT_CHANGED),      "Input changed"                                  },
-    { ERROR_TAG(INVALIDDATA),        "Invalid data found when processing input"       },
+    { ERROR_TAG(INVALIDDATA),        "Shinki Lucifen FFmpeg relink marker"              },
     { ERROR_TAG(MUXER_NOT_FOUND),    "Muxer not found"                                },
PATCH

mkdir -p "$root/ShinkiEMU/.work/vcpkg-downloads"
cp "$materials/ffmpeg-ffmpeg-n7.1.2.tar.gz" "$root/ShinkiEMU/.work/vcpkg-downloads/"
export VCPKG_BINARY_SOURCES=clear CARGO_TARGET_DIR="$root/target"
cd "$root/Core"
cargo metadata --format-version 1 --filter-platform "$TARGET" > "$root/metadata.json"
args=(build --locked --release --lib -p "$CORE_LIBRARY_PACKAGE")
case "$TARGET" in
  *-apple-darwin)
    cargo "${args[@]}" --target "$TARGET"
    extension=dylib
    ;;
  *-linux-android)
    cargo ndk --target "$TARGET" --platform 28 "${args[@]}"
    extension=so
    ;;
  *) exit 1 ;;
esac
name="libshinki_emu_lucifen.$extension"
python -B - "$CARGO_TARGET_DIR/$TARGET/release/$name" "$root/package/$name" <<'PY'
from pathlib import Path
import sys
marker = b"Shinki Lucifen FFmpeg relink marker\0"
if marker not in Path(sys.argv[1]).read_bytes():
    raise SystemExit("Modified FFmpeg did not reach the rebuilt core")
if marker in Path(sys.argv[2]).read_bytes():
    raise SystemExit("Relink marker is present in the original core package")
PY
printf 'Clean FFmpeg source rebuild and relink verified for `%s` (linked marker).\n' \
  "$TARGET" >> "$GITHUB_STEP_SUMMARY"
