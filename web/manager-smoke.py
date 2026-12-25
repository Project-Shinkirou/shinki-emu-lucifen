"""Exercise a local Manager preview with its own catalog and Worker."""
import argparse
import base64
import json
import sys
from importlib.metadata import version
from pathlib import Path
from urllib.parse import urlparse

from playwright.sync_api import sync_playwright


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("url", help="Loopback Manager preview with a local v2 feed")
    parser.add_argument("script", type=Path, help="Synthetic ScRiPt.LpK from native tests")
    args = parser.parse_args()
    url = urlparse(args.url)
    if url.scheme != "http" or url.hostname not in ("localhost", "127.0.0.1", "::1"):
        parser.error("Use a loopback HTTP preview")
    probe = Path(__file__).with_name("manager-smoke.js").read_text("utf8")
    encoded = base64.b64encode(args.script.read_bytes()).decode("ascii")
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="chrome")
        page = browser.new_page()
        # Exercise the real Web Audio clock and graph without opening an output device.
        page.add_init_script("""
            window.AudioContext = class extends AudioContext {
                constructor(options) {
                    super({ ...options, sinkId: { type: 'none' } })
                    if (this.sinkId?.type !== 'none') throw Error('Null audio sink unavailable')
                }
            }
        """)

        def log(*fields):
            print(*fields, file=sys.stderr, flush=True)

        log("Chrome", browser.version, "Playwright", version("playwright"))

        def observe_worker(worker):
            log("worker opened", worker.url)
            worker.on("close", lambda _: log("worker closed", worker.url))

        page.on("worker", observe_worker)
        page.on("pageerror", lambda e: log("page error", e))
        page.on("crash", lambda _: log("renderer crashed"))
        page.on("console", lambda msg: log("console", msg.type, msg.text[:500]))
        page.on("request", lambda req: log("request", req.method, req.url[:200]))
        page.on("response", lambda res: log(
            "response", res.status, res.url[:200], res.headers.get("content-length", "-")
        ))
        page.on("requestfailed", lambda req: log("request failed", req.url[:200], req.failure))

        def loopback_only(route):
            request = urlparse(route.request.url)
            if (request.scheme, request.netloc) == (url.scheme, url.netloc):
                route.continue_()
            else:
                log("blocked external request by design", request.netloc)
                route.abort()

        page.route("**/*", loopback_only)

        def confirm_local(dialog):
            if (
                dialog.type == "confirm"
                and "shinki.emu.lucifen" in dialog.message
                and url.netloc in dialog.message
            ):
                dialog.accept()
            else:
                dialog.dismiss()

        page.on("dialog", confirm_local)
        page.goto(args.url)
        page.wait_for_function("typeof window.shinki === 'function'")
        page.wait_for_selector("#splash", state="detached")
        events = page.evaluate(probe, encoded)
        print(json.dumps({"chrome": browser.version, "events": events}))
        browser.close()


if __name__ == "__main__":
    main()
