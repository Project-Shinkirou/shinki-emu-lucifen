# Shinki Lucifen

Native `shinki.emu.lucifen` core for ShinkiEMU ABI v4 (experimental). See [the core guide](Source/Cores/shinki.emu.lucifen/README.md) for game setup and use.

The standalone build targets are Windows x64, Linux x64, macOS ARM64 and x64, and Android ARM64 and x64. OpenHarmony ARM64 uses the embedded Manager build.

## Screenshots

Captured directly with `shinki-emu-headless run` (`shinki.emu.lucifen` 0.1.0-beta.2, 800×600) using user-supplied game data (*Oretachi ni Tsubasa wa Nai*).

<table>
  <tr>
    <td><img src="docs/assets/screenshots/title.webp" alt="Shinki Lucifen headless capture — Oretachi ni Tsubasa wa Nai title screen"></td>
    <td><img src="docs/assets/screenshots/gameplay.webp" alt="Shinki Lucifen headless capture — Oretachi ni Tsubasa wa Nai opening narration"></td>
  </tr>
  <tr>
    <td align="center"><sub>Title screen &amp; menu overlay</sub></td>
    <td align="center"><sub>In-game opening narration &amp; text compositing</sub></td>
  </tr>
</table>

## Single-resource patch transform

The optional `shinki.emu.patch_transform` extension, version `1`, handles
`sob.replace-text`. The input is the decoded bytes of one `SOB0` script or
`SOB2` library member, not an LPK archive. Pass the ASCII operation name and a
UTF-8 JSON parameters object separately:

```text
operation: sob.replace-text
```

```json
{"image_offset":12,"encoding":"cp932","expected":"あい","replacement":"うえ"}
```

All four fields are required; extra fields are rejected. `image_offset` is an
unsigned 32-bit byte offset from the start of the SOB image (the code and data
area after the headers), and must point into the data after the code.
`encoding` is `cp932` or `gbk`. `expected` must be nonempty and encode to the
exact bytes at the offset up to the next NUL. Both strings must be representable
in the selected encoding, contain no NUL, and occupy the same number of encoded
bytes. The result is the whole SOB with only those text bytes replaced. The
operation leaves the terminator, code, relocation table, and other bytes in place
and requires no game session or filesystem access.

## Build and test

Check out ShinkiEMU-CoreKit in `../CoreKit`. The fonts are included in this checkout. On Windows, use an x64 MSVC developer shell. On Linux, install the native build dependencies listed in [CI](.github/workflows/ci.yml), including ALSA development headers. On macOS, install the Xcode command-line tools and NASM, and set `MACOSX_DEPLOYMENT_TARGET=14.2` to match CI.

Set `target` to the native Rust target for your machine and run from the repository root.

```sh
target=x86_64-unknown-linux-gnu
rustup target add "$target"
cargo build --locked --workspace --target "$target"
cargo test --locked --workspace --target "$target"
```

On Linux, expose the pinned FFmpeg provider's built `lib` directory through `LD_LIBRARY_PATH` before running workspace tests. For Android, set `ANDROID_NDK_HOME` to the CI-pinned NDK and run `cargo ndk --target aarch64-linux-android --platform 28 test --locked --workspace --no-run` (replace the target with `x86_64-linux-android` for x64). CI compiles the Android tests without a device.

Use the exact CoreKit commit recorded in [CI](.github/workflows/ci.yml).

## CI packages

[The producer entry point](.shinki/core-ci.py) runs engine checks and records the locked release build. The pinned CoreKit `core-ci.yml` provides platform tools, resolves dependencies and license notices, and validates the staged package against the runtime descriptor. Routine pull requests check Linux x64. Branch pushes do not start a release.

Each native job builds its own release cdylib. CI resolves the native dependencies and licenses from that build's Cargo output, using the selected MSVC redistributable directory on Windows. It stages the ZIP, `core.json`, and `receipt.json` outside the checkout and verifies the package before upload. The ABI descriptor and package use `0.0.0-ci.<run-number>` for pull requests, the exact `version` supplied to `workflow_dispatch`, or the SemVer in the release tag. The receipt and the manifest's `source-commit.txt` bind the archive to the Lucifen checkout SHA. The receipt records the archive SHA-256.

Outside release runs, private CI uploads the verified artifact. Public CI uploads it on manual dispatch with `upload_reviewed_artifact` enabled after license review.

### Publish a standalone release

1. Review redistribution and publish the required ShinkiEMU Manager release first.
2. Tag a reviewed commit already on this repository's `main`. Use the exact product SemVer as the tag, for example `0.1.0-beta.1`, with no prefix. Reserve creation, updates, and deletion of these tags for release maintainers in the repository ruleset.
3. CoreKit verifies the desktop, Android and Web ZIPs and the iOS and OpenHarmony composition archives before publishing. The host signs the assembled mobile packages. For transient runner failures, rerun only the failed jobs.

## Local OpenHarmony integration

Use DevEco Studio's OpenHarmony 5.0.5 native SDK (API 17). Set `OHOS_SDK_NATIVE` to `sdk/default/openharmony/native` in that installation and configure Cargo's ARM64 OHOS linker and native compilers to use the SDK's Clang and sysroot. In that SDK-equipped shell, check the embedded runtime crate:

```sh
rustup target add aarch64-unknown-linux-ohos
cargo check --locked -p shinki-emu-lucifen --target aarch64-unknown-linux-ohos
```

This is an embedded build check. It does not produce a standalone archive or signed composition input.

See [origin revisions](ORIGINS.md) and [third-party notices](THIRD_PARTY_NOTICES.md). Commercial game data is supplied by the user.

## Licensing

This core as a whole is [GPL-3.0-only](LICENSE-GPL-3.0). Earlier grants remain valid for the code they cover. Retain the original [MIT](LICENSE-MIT) and [Apache](LICENSE-APACHE) notices. Third-party code and assets keep their own licenses.
