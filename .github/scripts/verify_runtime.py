#!/usr/bin/env python3
"""Check a verified first-party stage against the tracked spec and native ABI."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from zipfile import ZipFile


def verify_stage(args, manifest, version, source_marker):
    source = Path(__file__).resolve().parents[2]
    commit = os.environ["SHINKI_EMU_PRODUCT_SOURCE_COMMIT"]
    if source_marker != commit.encode("ascii"):
        raise SystemExit("Staged source marker differs from the producer commit")
    runtime = json.loads(subprocess.check_output(
        ["git", "show", f"{commit}:.shinki/runtime.json"], cwd=source
    ))
    runtime["target"] = args.target
    if not args.target.endswith("-android"):
        runtime["android_context"] = "optional"
    if (manifest["schema"], manifest["version"], manifest["runtime"]) != (
        "shinki.emu.core_package.v2", version, runtime
    ):
        raise SystemExit("Staged v2 manifest differs from the tracked runtime or build version")
    return runtime


def describe(library, runtime, version, include, work):
    (implementation,) = runtime["implementations"]
    source = Path(__file__).with_name("describe_core.c").resolve()
    windows = sys.platform == "win32"
    probe = work / ("describe-core.exe" if windows else "describe-core")
    if windows:
        command = ["cl.exe", "/nologo", "/std:c11", f"/I{include}", f"/Fe{probe}", str(source)]
    else:
        command = ["cc", "-std=c11", "-I", str(include), str(source), "-o", str(probe)]
        if sys.platform.startswith("linux"):
            command.append("-ldl")
    subprocess.run(command, cwd=work, check=True)
    env = os.environ.copy()
    env.pop("LD_LIBRARY_PATH", None)
    subprocess.run([str(probe), str(library), implementation["plugin_id"],
                    implementation["family_id"], runtime["display_name"], version],
                   cwd=work, env=env, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path)
    parser.add_argument("--target", required=True)
    parser.add_argument("--plugin-id", required=True)
    parser.add_argument("--mode", choices=("standalone", "signed-input"), required=True)
    parser.add_argument("--corekit", type=Path, required=True)
    args = parser.parse_args()
    version = os.environ["SHINKI_EMU_PRODUCT_VERSION"]
    if args.mode == "signed-input":
        manifest = args.artifact / args.target / args.plugin_id / "core.json"
        verify_stage(args, json.loads(manifest.read_bytes()), version,
                     manifest.with_name("source-commit.txt").read_bytes())
        return
    receipt = json.loads((args.artifact / "receipt.json").read_bytes())
    with ZipFile(args.artifact / receipt["archive"]["name"]) as package:
        manifest = json.loads(package.read("core.json"))
        runtime = verify_stage(args, manifest, version, package.read("source-commit.txt"))
        if args.target.endswith("-android"):
            return  # A desktop runner cannot load a Bionic ELF or bind JNI.
        include = args.corekit.resolve() / "Source/FamilyApi/shinki-emu-abi/include"
        with tempfile.TemporaryDirectory(prefix="describe-core-") as temp:
            work = Path(temp).resolve()
            # CoreKit has already verified the ZIP; only the flat runtime files can be loaded.
            for name in package.namelist():
                if "/" not in name and name != "core.json":
                    package.extract(name, work)
            describe(work / manifest["library"], runtime, version, include, work)


if __name__ == "__main__":
    main()
