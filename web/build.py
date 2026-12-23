"""Build the cooperative Lucifen core. Use an activated Emscripten SDK."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
root = here.parent
kit = root.parent / "CoreKit" / "Source"
browser = kit / "SDK/shinki-emu-browser"
target = Path(os.environ.get("CARGO_TARGET_DIR",root/"target")).absolute()
out = here/"out"
out.mkdir(exist_ok=True)
# A change to a write grant must update the installation descriptor too.
grants = json.loads((here / "web.json").read_text("utf8"))["userFiles"]
if "userFiles: " + repr(grants) + "," not in (here / "adapter.js").read_text("utf8"):
    raise SystemExit("Adapter and web.json userFiles disagree")
debug = "--debug" in sys.argv
profile = "debug" if debug else "release"
arch = "wasm32-unknown-emscripten"
# Recent Windows SDKs provide executable launchers. cc-rs still falls
# back to emcc.bat and emar.bat unless given target-specific tools.
if os.name == "nt":
    for variable, tool in (("CC", "emcc"), ("CXX", "em++"), ("AR", "emar"), ("RANLIB", "emranlib")):
        launcher = shutil.which(tool + ".exe")
        if launcher and variable + "_" + arch not in os.environ:
            os.environ.setdefault(variable + "_" + arch.replace("-", "_"), launcher)
# Scope remapping to this producer. Cargo passes encoded flags as separate
# arguments even when a checkout or toolchain path contains spaces.
build_env = os.environ.copy()
clang_flags = []
if not debug:
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home()/".cargo")).resolve()
    sysroot = Path(subprocess.check_output(
        ["rustc", "--print", "sysroot"], cwd=root, text=True
    ).strip())
    paths = [
        (root, "/src/lucifen"),
        (kit.parent, "/src/CoreKit"),
        (cargo_home, "/src/cargo"),
        (sysroot, "/src/rust"),
        (target, "/src/target"),
    ]
    flags = build_env.get("CARGO_ENCODED_RUSTFLAGS")
    if flags is None:
        flags = "\x1f".join(build_env.get("RUSTFLAGS", "").split())
    remaps = [f"--remap-path-prefix={path}={prefix}" for path, prefix in paths]
    build_env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(filter(None, [flags, *remaps]))
    clang_flags = [f"-ffile-prefix-map={path}={prefix}" for path, prefix in paths]
if "--link-only" not in sys.argv:
    subprocess.run(["cargo", "rustc", "--locked", "--target", arch,
        "-p", "shinki-emu-core-shinki-emu-lucifen", "--lib","--crate-type","staticlib",
        *([] if debug else ["--release"])], cwd=root, check=True, env=build_env)
subprocess.run(["em++", *clang_flags, "-std=c++17", "-fwasm-exceptions", "-O1" if debug else "-O2",
    "-I"+str(kit/"FamilyApi/shinki-emu-abi/include"),str(browser/"session.cpp"),
    str(target/arch/profile/"libshinki_emu_lucifen.a"),
    "--no-entry","-sMODULARIZE=1","-sEXPORT_ES6=1","-sEXPORT_NAME=createCore",
    "-sALLOW_MEMORY_GROWTH=1","-sSTACK_SIZE=8388608","-sINITIAL_MEMORY=100663296",
    "-sEXPORTED_RUNTIME_METHODS=FS,HEAPU8,UTF8ToString","-sASSERTIONS=0",
    "-sEXPORTED_FUNCTIONS=_malloc,_free,_shinki_lucifen_pcm,_shinki_emu_query",
    "-sFORCE_FILESYSTEM=1","-o","core.mjs"],cwd=out,check=True)
(out/"core.js").write_text((out/"core.mjs").read_text("utf8").replace("export default createCore;","")+"\n"+
    (browser/"bindings.js").read_text("utf8")+"\n"+(browser/"portable.js").read_text("utf8").replace(
        "export function renderAudio(", "function portableRenderAudio(")+"\n"+
    (here/"legacy.js").read_text("utf8"),"utf8")
shutil.copyfile(out/"core.wasm",out/"core_bg.wasm")

if not debug:
    # Inspect compiler outputs only. Never rewrite a binary or a package.
    for name in ("core_bg.wasm", "core.js"):
        data = (out / name).read_bytes()
        for directory in [Path.home(), *(path for path, _ in paths)]:
            for spelling in {str(directory), directory.as_posix()}:
                if (spelling + "/").encode() in data or (spelling + "\\").encode() in data:
                    raise SystemExit(f"Local source path found in {name}")
