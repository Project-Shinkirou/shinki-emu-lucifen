//! Browser audio is pulled by the player instead of a device thread.
use super::Channels;
use crate::movie::MovieAudio;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default, Clone)]
pub(crate) struct AudioControl {
    pub(crate) stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<Stream>>>,
}
struct Stream {
    channels: Arc<Mutex<Channels>>,
    movie: Option<Arc<Mutex<MovieAudio>>>,
    suspended: bool,
    accepted: u64,
}
impl AudioControl {
    pub(crate) fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub(crate) fn render(&self, samples: &mut [f32]) -> io::Result<()> {
        samples.fill(0.0);
        let mut guard = self.stream.lock().unwrap();
        if let Some(s) = guard.as_mut() {
            if !self.stop.load(Ordering::Acquire) && !s.suspended {
                super::mix_output(
                    &s.channels,
                    s.movie.clone(),
                    samples,
                    s.accepted,
                    s.accepted,
                    true,
                )?;
                s.accepted += (samples.len() / 2) as u64;
            }
        }
        Ok(())
    }
}
pub(crate) struct Mixer(AudioControl);
impl Mixer {
    pub(crate) fn open(control: AudioControl, channels: Arc<Mutex<Channels>>) -> io::Result<Self> {
        *control.stream.lock().unwrap() = Some(Stream {
            channels,
            movie: None,
            suspended: false,
            accepted: 0,
        });
        Ok(Self(control))
    }
    pub(crate) fn set_movie(&self, movie: Option<Arc<Mutex<MovieAudio>>>) {
        if let Some(s) = self.0.stream.lock().unwrap().as_mut() {
            s.movie = movie
        }
    }
    pub(crate) fn set_suspended(&self, v: bool) {
        if let Some(s) = self.0.stream.lock().unwrap().as_mut() {
            s.suspended = v
        }
    }
    pub(crate) fn check(&mut self) -> io::Result<()> {
        Ok(())
    }
    pub(crate) fn finish(self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for Mixer {
    fn drop(&mut self) {
        self.0.stream.lock().unwrap().take();
    }
}
