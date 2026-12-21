"""Package through Manager and smoke-test its local inventory in Chrome."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import hashlib
import json
import subprocess
import sys
import threading
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
MANAGER = Path(sys.argv[1]).resolve()
PREVIEW = Path(sys.argv[2]).resolve()
sys.path.insert(0, str(MANAGER / "Platforms/Web"))
import web

fixture = ROOT / "web/fixtures/ScRiPt.LpK"
if hashlib.sha256(fixture.read_bytes()).hexdigest() != (
    "0e0f01a90873b60a23b17f8f31ee7716bd6a20550031093cf400ea167b196ce1"
):
    raise ValueError("Expected the 2x1 native-test fixture")

handler = partial(SimpleHTTPRequestHandler, directory=str(PREVIEW))
with ThreadingHTTPServer(("127.0.0.1", 8092), handler) as server:
    url = "http://127.0.0.1:8092/"
    entry = web.package_core(ROOT, ROOT / "web/web.json", ROOT / "web/out", PREVIEW, url)
    web.write_feed(PREVIEW, [entry])
    package = PREVIEW / "v2/shinki.emu.lucifen-web.zip"
    with ZipFile(package) as archive:
        manifest = archive.read("core.json")
        for item in json.loads(manifest)["files"]:
            if hashlib.sha256(archive.read(item["path"])).hexdigest() != item["sha256"]:
                raise ValueError(item["path"])
        (PREVIEW / "v2/core.json").write_bytes(manifest)
    print(json.dumps(entry), flush=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        subprocess.run([
            sys.executable, ROOT / "web/manager-smoke.py", url, fixture,
        ], check=True, timeout=120)
    finally:
        server.shutdown()
