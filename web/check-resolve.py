"""Verify the producer's reachable Web dependencies, including build scripts."""
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TARGET = "wasm32-unknown-emscripten"
PRODUCER = "shinki-emu-core-shinki-emu-lucifen"
REPO = "https://github.com/Project-Shinkirou/RoukakuEngine"
EXPECTED = {
    "roukaku-" + name for name in (
        "asset byte-source core legacy-media media media-core observability package platform "
        "platform-common plugin-abi property-derive target text ui-core worker-budget"
    ).split()
}


def check(meta, revision):
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("Expected a full Roukaku commit")
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    pending = [p for p in meta["workspace_members"] if packages[p]["name"] == PRODUCER]
    seen = set()
    while pending:
        item = pending.pop()
        if item in seen:
            continue
        seen.add(item)
        for dep in nodes[item]["deps"]:
            if any(k["kind"] != "dev" for k in dep["dep_kinds"]):
                pending.append(dep["pkg"])
    expected_source = f"git+{REPO}?rev={revision}#{revision}"
    matched = {}
    for item in nodes:
        pkg = packages[item]
        if not pkg["name"].startswith("roukaku-"):
            continue
        if pkg["source"] != expected_source:
            raise ValueError(f"Unexpected Roukaku source: {item}")
        if item in seen:
            matched[pkg["name"]] = sorted(nodes[item]["features"])
    if matched.keys() != EXPECTED:
        raise ValueError(f"Web dependency set changed: {sorted(EXPECTED ^ matched.keys())}")
    return {"target": TARGET, "source": expected_source, "features": matched}


if __name__ == "__main__":
    meta = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET,
    ], cwd=ROOT))
    print(json.dumps(check(meta, sys.argv[1]), indent=2, sort_keys=True))
