"""Build the cooperative Lucifen core. Use an activated Emscripten SDK."""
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
if "--link-only" not in sys.argv:
    subprocess.run(["cargo", "rustc", "--locked", "--target", arch,
        "-p", "shinki-emu-core-shinki-emu-lucifen", "--lib","--crate-type","staticlib",
        *([] if debug else ["--release"])], cwd=root, check=True)
subprocess.run(["em++", "-std=c++17", "-fwasm-exceptions", "-O1" if debug else "-O2",
    "-I"+str(kit/"FamilyApi/shinki-emu-abi/include"),str(browser/"session.cpp"),
    str(target/arch/profile/"libshinki_emu_lucifen.a"),
    "--no-entry","-sMODULARIZE=1","-sEXPORT_ES6=1","-sEXPORT_NAME=createCore",
    "-sALLOW_MEMORY_GROWTH=1","-sSTACK_SIZE=8388608","-sINITIAL_MEMORY=100663296",
    "-sEXPORTED_RUNTIME_METHODS=FS,HEAPU8,UTF8ToString","-sASSERTIONS=0",
    "-sEXPORTED_FUNCTIONS=_malloc,_free,_shinki_lucifen_pcm,_shinki_emu_query",
    "-sFORCE_FILESYSTEM=1","-o","core.mjs"],cwd=out,check=True)
(out/"core.js").write_text((out/"core.mjs").read_text("utf8").replace("export default createCore;","")+"\n"+
    (browser/"bindings.js").read_text("utf8")+"\n"+(here/"audio.js").read_text("utf8"),"utf8")
shutil.copyfile(out/"core.wasm",out/"core_bg.wasm")
