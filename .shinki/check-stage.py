"""Additional product checks on the staged release before CoreKit verification."""
import json
import os
from pathlib import Path

target = os.environ["CORE_TARGET"]
if os.environ["CORE_MODE"] == "standalone":
    receipt = json.loads(Path("core-artifact/receipt.json").read_bytes())
    for key in ("repo", "commit", "version"):
        if receipt[key] != os.environ["CORE_" + key.upper()]:
            raise SystemExit(f"Unexpected receipt {key}")
    if target.endswith("-apple-darwin"):
        if json.loads(Path("core-build-input/closure.json").read_bytes())["runtime"]:
            raise SystemExit("Unexpected macOS runtime dylibs")
    if target.endswith(("-apple-darwin", "-linux-android")):
        import subprocess
        subprocess.run(["bash", "-euo", "pipefail", "producer/.shinki/check-library.sh"], check=True)
