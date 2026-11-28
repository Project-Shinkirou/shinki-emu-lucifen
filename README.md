# Shinki Lucifen

Native `shinki.emu.lucifen` core for ShinkiEMU ABI v3. See [the core guide](Source/Cores/shinki.emu.lucifen/README.md) for game setup and use.

The standalone target is Windows x64. OpenHarmony ARM64 is an embedded Manager use case, not a standalone package target.

## Build and test

Check out ShinkiEMU-CoreKit in `../CoreKit`. The fonts are included in this checkout; no Manager source is needed. Run from this directory in an x64 MSVC developer shell:

```sh
cargo build --locked --workspace --target x86_64-pc-windows-msvc
cargo test --locked --workspace --target x86_64-pc-windows-msvc
```

For the staged sibling checkout, set the `COREKIT_REF` Actions variable to the CoreKit commit SHA. If CoreKit is private, set `COREKIT_READ_TOKEN` to a read-only token for it.

See [origin revisions](ORIGINS.md) and [third-party notices](THIRD_PARTY_NOTICES.md). Commercial game data is supplied by the user.
