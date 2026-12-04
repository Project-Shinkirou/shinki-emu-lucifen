# Lucifen FFmpeg source and local replacement

This standalone core uses FFmpeg 7.1.2 under LGPL-2.1-or-later. The copyright and license text is in `licenses/ffmpeg/copyright`. You may modify FFmpeg and reverse engineer the combined work to debug your modifications as permitted by the LGPL.

`build.json` records the vcpkg registry and port tree, target triplet, actual release configuration, toolchain and native library hashes. This directory contains the verified FFmpeg upstream archive, vcpkg FFmpeg port and patches, Lucifen sources (`core-source.tar.gz`), the FFmpeg provider and triplets from the locked ShinkiEMU revision (`ffmpeg-provider-source.tar.gz`), and the sibling CoreKit checkout (`corekit-source.tar.gz`). The other pinned Rust sources are listed in `../pinned-sources.txt`; Cargo resolves them from the core's lockfile. No game files are needed to rebuild.

Historical ShinkiEMU fonts and media fixtures are kept as Git LFS pointers in the provider archive. Lucifen uses the fonts from `Core/Assets/Fonts`; those provider assets are not used to rebuild it.

## Rebuild with a modified FFmpeg

1. Extract the core, provider and CoreKit source archives into one scratch directory. Their top-level directories are `Core`, `ShinkiEMU`, and `CoreKit`. Extract `vcpkg-ffmpeg-port.tar.gz` into an `overlay` subdirectory, so it contains `overlay/ffmpeg/portfile.cmake`. Modify FFmpeg by adding your patch to that directory and to the portfile's `PATCHES` list. Keep the FFmpeg ABI, enabled features and architecture compatible with the original build.
2. Work in a path without spaces, as required by the FFmpeg port. Use the toolchains and target recorded in `build.json`. Start Windows builds in an x64 Visual Studio Developer shell. On a matching Mac use Xcode, CMake, Ninja, autoconf, automake, libtool, pkgconf, yasm, and NASM on Intel. For Android on Linux use the pinned NDK, `cargo-ndk` 4.1.2, build-essential, libclang, CMake, Ninja, pkg-config, autoconf, automake, libtool, NASM and yasm. Install the Rust target recorded in `build.json`.
3. Point Cargo at the extracted native provider. Add the table below to `Core/Cargo.toml`. Create `ShinkiEMU/build/vcpkg/ffmpeg/vcpkg-configuration.json` with `{"overlay-ports":["/absolute/path/overlay"]}`, substituting an absolute path to your `overlay` directory (use forward slashes on Windows). The provider passes this manifest to the pinned vcpkg and builds from the modified port. Use a clean provider tree and Cargo output directory, set `VCPKG_BINARY_SOURCES=clear`, and do not reuse an earlier native installation.

   ```toml
   [patch."https://github.com/Project-Shinkirou/ShinkiEMU"]
   shinki-emu-ffmpeg = { path = "../ShinkiEMU/Source/Native/shinki-emu-ffmpeg" }
   ```

4. In `ShinkiEMU/Source/Tools/shinki-emu-build/Cargo.toml`, change the package version from `0.1.0` to `0.1.0+ffmpeg-relink`. This keeps Cargo from conflating this local build helper with the sibling CoreKit package of the same name and version. From `Core`, run `cargo metadata --format-version 1 --filter-platform TARGET` once to resolve the local provider, then rebuild using the same target:

   ```sh
   # macOS only (Bash)
   export MACOSX_DEPLOYMENT_TARGET=13.0

   # macOS or Windows
   cargo build --locked --release --lib -p shinki-emu-core-shinki-emu-lucifen --target TARGET
   # Android (ANDROID_NDK_HOME selects the recorded NDK)
   cargo ndk --target TARGET --platform 28 build --locked --release --lib -p shinki-emu-core-shinki-emu-lucifen
   ```

5. On Windows, where FFmpeg is shared, replace the released FFmpeg DLLs together with the corresponding DLLs from `ShinkiEMU/.work/vcpkg-installs/x64-windows-*/installed/x64-windows/bin/`. On macOS and Android, FFmpeg is static: replace the entire core library in a local extracted copy with the rebuilt dylib or `.so` from `Core/target/TARGET/release/`. For macOS set its install name first (`install_name_tool -id @rpath/libshinki_emu_lucifen.dylib`) and ad-hoc sign (`codesign --force --sign -`). Fully quit and restart the host so it loads the modified library. The official ZIP and its signatures/hashes describe the original bytes; this procedure produces a local replacement, not an official update.
