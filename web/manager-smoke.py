"""Exercise a local Manager preview with its own catalog and Worker."""
import argparse
import base64
import json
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
        page.route("**/*", lambda route: (
            route.continue_() if urlparse(route.request.url).netloc == url.netloc else route.abort()
        ))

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
