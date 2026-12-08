#!/usr/bin/env python3
"""Archive CoreKit-verified mobile stages and extend the pinned release target list."""
import argparse
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
from zipfile import ZIP_DEFLATED, ZipFile

MOBILE_PLATFORMS = {
    "aarch64-apple-ios": "ios-aarch64",
    "aarch64-unknown-linux-ohos": "ohos-aarch64",
}


def package(args):
    from stage_core import (SCHEMA_V2, SIGNED, cargo_outputs, digest, json_bytes,
                            json_doc, require)
    from verify_core_asset import verify_signed_input, verify_standalone

    target, plugin = args.target, args.plugin_id
    stage = args.stage.resolve(strict=True)
    closure_path = args.closure.resolve(strict=True)
    verify_signed_input(stage, plugin, target)
    payload = stage / target / plugin
    manifest = json_doc(payload / "core.json")
    origin = json_doc(payload / "origin.json")
    require(manifest["schema"] == SCHEMA_V2 and "identity" not in manifest,
            "expected a first-party v2 mobile package")
    build_args = SimpleNamespace(**vars(args), mode="signed-input")
    report, _, library, _ = cargo_outputs(build_args, args.source.resolve(), SIGNED[target])
    closure = json_doc(closure_path)
    require(library.name == manifest["library"] and digest(library) == closure["library"]["sha256"]
            and digest(payload / library.name) == closure["library"]["sha256"]
            and closure["target"] == target, "stage does not match the Cargo library and closure")

    version = manifest["version"]
    slug = plugin.lower().replace(".", "-").replace("_", "-")
    name = f"shinki-emu-core-{slug}-{version}-{MOBILE_PLATFORMS[target]}.zip"
    output = args.output.resolve()
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".mobile-zip-") as temp:
        staged = Path(temp) / "package"
        staged.mkdir()
        archive = staged / name
        with ZipFile(archive, "x", compression=ZIP_DEFLATED, allowZip64=False) as zipped:
            for member in sorted(["core.json", *(file["path"] for file in manifest["files"])]):
                zipped.write(payload / member, member)
        (staged / "core.json").write_bytes((payload / "core.json").read_bytes())
        receipt = {**origin, "plugin_id": plugin, "version": version,
                   "core_build_sha256": digest(report), "closure_sha256": digest(closure_path),
                   "archive": {"name": name, "size": archive.stat().st_size, "sha256": digest(archive)}}
        (staged / "receipt.json").write_bytes(json_bytes(receipt))
        verify_standalone(staged, plugin, target)
        require(not output.exists(), f"output must be new: {output}")
        staged.rename(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corekit", required=True, type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    zip_parser = commands.add_parser("package")
    for name in ("stage", "source", "cargo-messages", "closure", "output"):
        zip_parser.add_argument(f"--{name}", required=True, type=Path)
    for name in ("plugin-id", "producer", "library-package"):
        zip_parser.add_argument(f"--{name}", required=True)
    zip_parser.add_argument("--target", choices=MOBILE_PLATFORMS, required=True)
    commands.add_parser("publish", add_help=False)
    args, remaining = parser.parse_known_args()
    sys.path.insert(0, str(args.corekit.resolve() / "tools/core-ci"))
    if args.command == "publish":
        from publish_core import PLATFORMS, main as publish
        PLATFORMS.update(MOBILE_PLATFORMS)
        sys.argv = [sys.argv[0], *remaining]
        publish()
    elif remaining:
        parser.error(f"unexpected arguments: {' '.join(remaining)}")
    else:
        package(args)


if __name__ == "__main__":
    main()
