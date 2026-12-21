# Lucifen in an Emscripten Worker

Check out Project-Shinkirou/ShinkiEMU-CoreKit at
`c13dadc7666331568e3305220fb072a9595c2712` in the sibling directory `CoreKit`.
Cargo fetches RoukakuEngine at `7acb79146ca0bfb382a76563007caee5481ec491`.
The lockfile records the old CoreKit dependency IDs as replacement keys.
Run `python web/check-resolve.py 7acb79146ca0bfb382a76563007caee5481ec491`
to verify the actual Web dependency graph. Install Rust stable with wasm32-unknown-emscripten and activate Emscripten 6.0.6. Run from the producer checkout.

```sh
python web/build.py --debug
```

Pass web/web.json as a prebuilt producer to the Manager Web builder. Archive reads use synchronous slices of the selected files in the game Worker. The CPU compositor and audio mixer use the same VM steps as desktop. The browser audio adapter is pull-driven. The worker owns its directory overlay. Manager synchronizes the save area on a timer and on exit.

The Windows and browser sessions both expose can_save and open_save_menu. The first returns a Boolean. The second requests the original menu and must be invoked outside a nested call. Acknowledgement is not a save receipt.

Movie decoding, mobile browsers, writeback to physical folders and suspended-tab timing need additional validation. Use a copy or a read-only import when testing.

## Local Manager regression

Serve the Manager preview with a local v2 feed containing this producer's ZIP.
The synthetic ScRiPt.LpK must be the 2 by 1 fixture produced by the game helper
in Source/Families/shinki-emu-lucifen/src/native/tests.rs. Use Chrome and the
Python Playwright package.

```sh
python web/manager-smoke.py http://127.0.0.1:8092/ web/fixtures/ScRiPt.LpK
```

The test uses Manager's catalog installer, Worker and player. It checks the
expected CPU color, sends pointer and keyboard events, pulls stereo PCM and
reopens sessions. It also reuses one module to check file isolation and the
audio phase reset. The script does not play sound or react to input. The
overlay marker checks the adapter only. It is not a native game save.
