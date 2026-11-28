# Shinki Lucifen

Native `shinki.emu.lucifen` core for ShinkiEMU ABI v3. See [the core guide](Source/Cores/shinki.emu.lucifen/README.md) for game setup and use.

The standalone target is Windows x64. OpenHarmony ARM64 is an embedded Manager use case, not a standalone package target.

## Build and test

Check out ShinkiEMU-CoreKit in `../CoreKit`. The fonts are included in this checkout; no Manager source is needed. Run from this directory in an x64 MSVC developer shell:

```sh
cargo build --locked --workspace --target x86_64-pc-windows-msvc
cargo test --locked --workspace --target x86_64-pc-windows-msvc
```

Use the exact CoreKit commit recorded in [CI](.github/workflows/ci.yml). If CoreKit is private, set `COREKIT_READ_TOKEN` to a read-only token for it.

## CI packages

The Windows x64 job builds its own release cdylib. CI resolves the native dependencies and licenses from that build's Cargo output and the selected MSVC redistributable directory, stages the ZIP, `core.json`, and `receipt.json` outside the checkout, and verifies the package before upload. The ABI descriptor and package use `0.1.0-ci.<run-number>` for push and pull-request builds or the exact `version` supplied to `workflow_dispatch`. The receipt and the manifest's `source-commit.txt` bind the archive to the Lucifen checkout SHA. The job summary records the verified archive SHA-256.

Private runs upload the verified CI artifact. Public runs upload only on manual dispatch with `upload_reviewed_artifact` enabled after license review. This workflow creates no releases. Linux, macOS, Android, and iOS have no hosted build or package rows here.

## Local OpenHarmony integration

Use DevEco Studio's OpenHarmony 5.0.5 native SDK (API 17). Set `OHOS_SDK_NATIVE` to `sdk/default/openharmony/native` in that installation and configure Cargo's ARM64 OHOS linker and native compilers to use the SDK's Clang and sysroot. In that SDK-equipped shell, check the embedded runtime crate:

```sh
rustup target add aarch64-unknown-linux-ohos
cargo check --locked -p shinki-emu-lucifen --target aarch64-unknown-linux-ohos
```

This is an embedded build check. It does not produce a standalone archive or signed composition input.

See [origin revisions](ORIGINS.md) and [third-party notices](THIRD_PARTY_NOTICES.md). Commercial game data is supplied by the user.
