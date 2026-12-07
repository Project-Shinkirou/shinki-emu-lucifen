#!/usr/bin/env python3
"""Add the FFmpeg sources and build recipe for the selected Cargo build to its closure."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
from urllib.request import urlopen


FFMPEG_ARCHIVE = "ffmpeg-ffmpeg-n7.1.2.tar.gz"
FFMPEG_URL = "https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n7.1.2"
FFMPEG_SHA512 = (
    "8411c45f71d2d61184b11e2a786137044a80d9b979a7e2e8513efc5e716b3360bff"
    "4533a13875dd4bca492b97b97f0384f7fb4f3d796802e81981b0857d18a2b"
)
FFMPEG_PORT = "59518ca90a049b55ae15820a6ccfb5165af2e359"
TRIPLETS = {
    "x86_64-pc-windows-msvc": "x64-windows",
    "x86_64-unknown-linux-gnu": "x64-linux-dynamic",
    "x86_64-apple-darwin": "x64-osx",
    "aarch64-apple-darwin": "arm64-osx",
    "aarch64-apple-ios": "arm64-ios",
    "aarch64-unknown-linux-ohos": "arm64-ohos",
    "aarch64-linux-android": "arm64-android-ffmpeg",
    "x86_64-linux-android": "x64-android-ffmpeg",
}
DEST = "licenses/ffmpeg-source"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def git(path, *args):
    return run("git", "-C", str(path), *args)


def archive_git(repo, tree, output, prefix, *, skip_lfs=False):
    env = dict(os.environ, GIT_LFS_SKIP_SMUDGE="1") if skip_lfs else None
    with output.open("xb") as stream:
        subprocess.run(["git", "-C", str(repo), "archive", "--format=tar.gz",
                        f"--prefix={prefix}/", tree], stdout=stream, check=True, env=env)


def read_ffmpeg_report(messages, provider_repo, provider_commit, installed):
    with messages.open(encoding="utf-8") as stream:
        rows = [json.loads(line) for line in stream]
    require([row["success"] for row in rows if row["reason"] == "build-finished"] == [True],
            "expected one successful Cargo JSON build")
    expected = f"git+{provider_repo}?rev={provider_commit}#shinki-emu-ffmpeg@0.1.0"
    manifests = {
        Path(row["manifest_path"]).resolve() for row in rows
        if row["reason"] == "compiler-artifact" and row["target"]["name"] == "shinki_emu_ffmpeg"
        and row["package_id"] == expected
    }
    require(len(manifests) == 1, "expected one FFmpeg provider from the selected public source")
    manifest = manifests.pop()
    provider = manifest.parents[3]
    require(manifest == provider / "Source/Native/shinki-emu-ffmpeg/Cargo.toml",
            "unexpected FFmpeg provider layout")
    reports = [Path(row["out_dir"]) / "native-inputs.json" for row in rows
               if row["reason"] == "build-script-executed" and row["package_id"] == expected]
    require(len(reports) == 1, "expected one FFmpeg native-inputs.json from the release build")
    report = json.loads(reports[0].read_bytes())
    notices = [Path(entry["source"]).resolve() for entry in report["licenses"]
               if entry["dest"] == "licenses/ffmpeg/copyright"]
    require(len(notices) == 1, "expected one FFmpeg copyright file from the release build")
    prefix = notices[0].parents[2]
    require(prefix.name == installed and notices[0] == prefix / "share/ffmpeg/copyright",
            "FFmpeg installation does not match the expected target triplet")
    return provider, prefix, notices[0], {Path(path) for path in report["runtime"]}


def ffmpeg_configuration(path, shared):
    data = path.read_bytes()
    require(b"libavutil license: LGPL version 2.1 or later\x00" in data,
            f"{path.name} does not report the expected LGPL license")
    configs = {match.decode("ascii") for match in re.findall(rb"--prefix=[ -~]+\x00", data)
               if b"--disable-autodetect" in match}
    require(len(configs) == 1, f"could not identify one configure string in {path.name}")
    config = configs.pop().rstrip("\0")
    for feature in ("gpl", "nonfree", "version3"):
        require(f"--enable-{feature}" not in config.split(), f"FFmpeg enabled {feature}")
    require(("--enable-shared" in config.split()) == shared,
            "FFmpeg configure string does not match the expected linkage")
    return config


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cargo-messages", "closure", "instructions"):
        parser.add_argument(f"--{name}", required=True, type=Path)
    for name in ("target", "source-repo", "source-commit", "provider-repo", "provider-commit"):
        parser.add_argument(f"--{name}", required=True)
    parser.add_argument("--corekit-commit", required=True)
    args = parser.parse_args()
    try:
        collect(args)
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.exit(1, f"FFmpeg corresponding source: {exc}\n")


def collect(args):
    target = args.target
    triplet = TRIPLETS[target]
    provider, prefix, copyright_file, reported_runtime = read_ffmpeg_report(
        args.cargo_messages, args.provider_repo, args.provider_commit, triplet)
    corekit = args.source.resolve().parent / "CoreKit"
    for checkout, commit in ((args.source, args.source_commit), (provider, args.provider_commit),
                             (corekit, args.corekit_commit)):
        require(git(checkout, "rev-parse", "HEAD") == commit, f"wrong checkout revision: {checkout}")
        require(not git(checkout, "status", "--porcelain", "--untracked-files=no"),
                f"tracked changes in {checkout}")
    closure = json.loads(args.closure.read_bytes())
    require(closure["target"] == target, "closure target does not match the source bundle")
    manifest = json.loads((provider / "build/vcpkg/ffmpeg/vcpkg.json").read_bytes())
    work = provider / ".work"
    if override := os.environ.get("SHINKI_EMU_VCPKG_ROOT"):
        vcpkg = Path(override).resolve()
    else:
        vcpkg = work / "vcpkg"
    baseline = manifest["builtin-baseline"]
    require(git(vcpkg, "rev-parse", "HEAD") == baseline and
            not git(vcpkg, "status", "--porcelain", "--untracked-files=no"),
            "vcpkg checkout differs from the FFmpeg baseline")
    registry = json.loads(git(vcpkg, "show", "HEAD:versions/f-/ffmpeg.json"))["versions"]
    require(any(row.get("version") == "7.1.2" and row.get("port-version") == 0
                and row["git-tree"] == FFMPEG_PORT for row in registry)
            and {"name": "ffmpeg", "version": "7.1.2"} in manifest["overrides"],
            "FFmpeg port no longer matches its corresponding-source recipe")

    output = args.closure.resolve().parent / "ffmpeg-source"
    output.mkdir()
    upstream = output / FFMPEG_ARCHIVE
    cached = work / "vcpkg-downloads" / FFMPEG_ARCHIVE
    if cached.is_file():
        shutil.copyfile(cached, upstream)
    else:
        # A vcpkg binary-cache hit need not fetch the source archive.
        with urlopen(FFMPEG_URL, timeout=60) as download, upstream.open("xb") as stream:
            shutil.copyfileobj(download, stream)
    require(sha(upstream, "sha512") == FFMPEG_SHA512, "FFmpeg source archive SHA-512 mismatch")
    with tarfile.open(upstream, "r:gz") as tar:
        license_bytes = tar.extractfile("FFmpeg-n7.1.2/COPYING.LGPLv2.1").read()
    require(copyright_file.read_bytes().replace(b"\r\n", b"\n") == license_bytes,
            "installed FFmpeg license differs from the source LGPL-2.1 license")

    shared = target.endswith(("-windows-msvc", "-linux-gnu"))
    if shared:
        windows = target.endswith("-windows-msvc")
        pattern = r"(?:av|sw)[a-z]+-\d+\.dll" if windows else r"lib(?:av|sw)[a-z]+\.so\.\d+"
        libraries = {entry["dest"]: Path(entry["source"]) for entry in closure["runtime"]
                     if re.fullmatch(pattern, entry["dest"])}
        # The provider stages Linux DSOs with $ORIGIN before reporting them.
        reported = {path.name: path for path in reported_runtime}
        require(all(name in reported and path.samefile(reported[name]) for name, path in libraries.items()),
                "staged FFmpeg libraries differ from the Cargo native report")
        avutil = [path for name, path in libraries.items() if name.startswith(("avutil-", "libavutil.so."))]
    else:
        require(not any(name.startswith(("libav", "libsw")) for name in
                        (entry["dest"] for entry in closure["runtime"])),
                "expected a statically linked FFmpeg closure")
        libraries = {path.name: path for path in (prefix / "lib").glob("lib*.a")}
        avutil = [libraries["libavutil.a"]]
    require(len(avutil) == 1, "expected one libavutil in the selected FFmpeg library set")
    configuration = ffmpeg_configuration(avutil[0], shared)

    archive_git(vcpkg, FFMPEG_PORT, output / "vcpkg-ffmpeg-port.tar.gz", "ffmpeg")
    (output / "VCPKG-LICENSE.txt").write_text(git(vcpkg, "show", "HEAD:LICENSE.txt") + "\n", encoding="utf-8")
    archive_git(args.source, args.source_commit, output / "core-source.tar.gz", "Core")
    # The historical provider's own fonts and media fixtures are not Lucifen
    # build inputs. Keep their Git LFS pointers rather than fetching assets.
    archive_git(provider, args.provider_commit, output / "ffmpeg-provider-source.tar.gz",
                "ShinkiEMU", skip_lfs=True)
    archive_git(corekit, args.corekit_commit, output / "corekit-source.tar.gz", "CoreKit")
    shutil.copyfile(args.instructions, output / "SOURCE.md")
    toolchain = {"rustc": run("rustc", "-Vv"),
                 "vcpkg": run(str(vcpkg.resolve() / ("vcpkg.exe" if os.name == "nt" else "vcpkg")), "version")}
    if target.endswith("-windows-msvc"):
        toolchain["MSVC"] = os.environ["VCToolsVersion"]
        toolchain["Windows SDK"] = os.environ["WindowsSDKVersion"]
    elif "-apple-" in target:
        sdk = "iphoneos" if target.endswith("-apple-ios") else "macosx"
        toolchain.update({"Xcode": run("xcodebuild", "-version"),
                          f"{sdk} SDK": run("xcrun", "--sdk", sdk, "--show-sdk-version"),
                          "Clang": run("xcrun", "--sdk", sdk, "clang", "--version")})
    elif target.endswith("-linux-ohos"):
        sdk = Path(os.environ["OHOS_SDK_NATIVE"])
        toolchain["Clang"] = run(str(sdk / "llvm/bin/clang.exe"), "--version")
    elif target.endswith("-linux-gnu"):
        toolchain["C compiler"] = run("cc", "--version")
    else:
        ndk = Path(os.environ["ANDROID_NDK_HOME"])
        toolchain["NDK"] = (ndk / "source.properties").read_text(encoding="utf-8").strip()
        prebuilt = ndk / "toolchains/llvm/prebuilt"
        clang = prebuilt / ("windows-x86_64/bin/clang.exe" if os.name == "nt" else "linux-x86_64/bin/clang")
        toolchain["Clang"] = run(str(clang), "--version")
        toolchain["cargo-ndk"] = run("cargo", "ndk", "--version")
    metadata = {
        "target": target, "vcpkg_triplet": triplet, "vcpkg_commit": baseline, "vcpkg_ffmpeg_tree": FFMPEG_PORT,
        "core": {"repo": args.source_repo, "commit": args.source_commit},
        "ffmpeg_provider": {"repo": args.provider_repo, "commit": args.provider_commit},
        "corekit": {"repo": "https://github.com/Project-Shinkirou/ShinkiEMU-CoreKit", "commit": args.corekit_commit},
        "ffmpeg_source_sha512": FFMPEG_SHA512, "ffmpeg_configuration": configuration,
        "ffmpeg_linkage": "shared" if shared else "static", "ffmpeg_license": "LGPL-2.1-or-later",
        "native_library_sha256": {name: sha(path) for name, path in sorted(libraries.items())},
        "cargo_messages_sha256": sha(args.cargo_messages), "unsigned_cargo_core_sha256": closure["library"]["sha256"],
        "toolchain": toolchain,
    }
    (output / "build.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    for path in sorted(output.iterdir()):
        closure["licenses"].append({"source": str(path), "dest": f"{DEST}/{path.name}", "sha256": sha(path)})
    args.closure.write_text(json.dumps(closure, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
