#!/usr/bin/env python3
"""Attach the Lucifen FFmpeg corresponding sources to a release closure."""

import argparse
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    for name in ("corekit", "cargo-messages", "closure"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    args = parser.parse_args()
    corekit = args.corekit.resolve(strict=True)
    provider_commit = subprocess.check_output(
        ["git", "-C", str(corekit), "rev-parse", "HEAD"], text=True,
    ).strip()
    source = Path(__file__).resolve().parent.parent
    closure = args.closure.resolve(strict=True)
    subprocess.run([
        sys.executable, "-B", str(source / ".github/scripts/ffmpeg_source.py"),
        "--source", str(source), "--target", args.target,
        "--source-repo", "https://github.com/Project-Shinkirou/shinki-emu-lucifen",
        "--source-commit", os.environ["SHINKI_EMU_PRODUCT_SOURCE_COMMIT"],
        "--provider-repo", "https://github.com/Project-Shinkirou/ShinkiEMU",
        "--provider-commit", "13db5b7b17620d52ae85427fbc5a20f45bc65213",
        "--corekit-commit", provider_commit,
        "--instructions", str(source / "docs/licenses/shinki-emu-lucifen/FFMPEG.md"),
        "--cargo-messages", str(args.cargo_messages.resolve(strict=True)), "--closure", str(closure),
    ], cwd=source, check=True)


if __name__ == "__main__":
    main()
