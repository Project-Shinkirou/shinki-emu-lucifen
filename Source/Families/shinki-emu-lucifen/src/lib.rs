//! Portable Lucifen bytecode and resource runtime.

#[cfg(target_arch = "wasm32")]
mod worker_fs;
#[cfg(not(target_arch = "wasm32"))]
use std::fs as worker_fs;

fn try_exists(path: &std::path::Path) -> std::io::Result<bool> {
    #[cfg(not(target_arch = "wasm32"))]
    return path.try_exists();
    #[cfg(target_arch = "wasm32")]
    match worker_fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

mod animation;
mod app;
mod assets;
mod dialogue;
mod effects;
mod game;
mod graphics;
mod host;
mod input;
mod menu;
mod movie;
mod native;
mod random;
mod sound;
mod staff;
mod state;
mod strip;
mod text;
mod timing;
mod vm;
mod voice;

pub use assets::GameAssets;
pub use game::Game;
pub use graphics::{Graphics, Surface};
pub use host::Host;
pub use native::lucifen_query;
#[cfg(target_arch="wasm32")]
pub use native::shinki_lucifen_pcm;
#[cfg(feature = "dynamic-plugin-export")]
pub use native::shinki_emu_query;
pub use vm::{Address, NativeCall, Step, Vm, Word};
