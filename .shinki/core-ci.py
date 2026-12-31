"""Build the tested cdylib and leave staging to CoreKit."""
import argparse
import os
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--target", required=True)
parser.add_argument("--mode", choices=("standalone", "signed-input"), required=True)
parser.add_argument("--out", required=True, type=Path)
args = parser.parse_args()
# Keep the workspace and Web builds on the reviewed checkout.
kit = Path("../CoreKit")
checkout = Path("../corekit")
if checkout.is_dir():
    if not kit.exists():
        kit.symlink_to("corekit", target_is_directory=True)
    if not kit.samefile(checkout):
        parser.error("CoreKit sibling does not match the workflow checkout")
target = args.target
ios = "-apple-ios" in target
android = target.endswith("-linux-android")
if ios != (args.mode == "signed-input"):
    parser.error("iOS requires a signed input; OpenHarmony uses first-party-ohos.yml")
library = "shinki-emu-core-shinki-emu-lucifen"
if android:
    ndk = os.environ.get("ANDROID_NDK_HOME") or os.environ.get("ANDROID_NDK_ROOT")
    if not ndk:
        parser.error("Android build requires ANDROID_NDK_HOME")
    os.environ.setdefault(
        "CARGO_NDK_SYSROOT_PATH",
        str(Path(ndk) / "toolchains/llvm/prebuilt/linux-x86_64/sysroot"),
    )
os.environ["CARGO_INCREMENTAL"] = "0"
if target.endswith("-apple-darwin"):
    os.environ["MACOSX_DEPLOYMENT_TARGET"] = "14.2"
graph = subprocess.check_output([
    "cargo", "tree", "--locked", "-p", library, "--target", target,
    "--edges", "normal,build", "--prefix", "none",
], text=True)
if any(line.startswith(("ffmpeg-next ", "ffmpeg-sys-next ", "shinki-emu-ffmpeg "))
       for line in graph.splitlines()):
    raise SystemExit("Unexpected FFmpeg dependency in the release graph")
if not (ios or android):
    for command in ("build", "test"):
        subprocess.run(["cargo", command, "--locked", "--workspace", "--target", target], check=True)
elif android:
    subprocess.run(["cargo", "test", "--locked", "--workspace", "--target", target, "--no-run"], check=True)
args.out.mkdir(parents=True, exist_ok=True)
command = ["cargo", "build", "--locked", "--release", "--lib", "-p", library,
           "--target", target, "--message-format=json-render-diagnostics"]
with (args.out / "cargo.jsonl").open("wb") as output:
    subprocess.run(command, stdout=output, check=True)
