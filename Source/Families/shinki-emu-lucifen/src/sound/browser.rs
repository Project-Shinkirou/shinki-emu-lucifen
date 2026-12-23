//! The cooperative pump produces bounded blocks for the host worklet.
use super::Channels;
use crate::movie::MovieAudio;
use shinki_emu_abi as abi;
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
    // The validated table lives on Session, never in the shared mixer.
    pub(crate) fn pump(&self, out: &abi::AudioOutputV1) -> Result<(), abi::Status> {
        let mut progress = abi::AudioProgressV1::default();
        let status = unsafe { out.progress.unwrap()(out.context, &mut progress) };
        if status != abi::OK {
            return Err(status);
        }
        let mut guard = self.stream.lock().unwrap();
        let Some(s) = guard.as_mut() else {
            return Ok(());
        };
        if self.stop.load(Ordering::Acquire) || s.suspended {
            return Ok(());
        }
        let played = progress.played_frames;
        let mut accepted = progress.accepted_frames;
        // Manager requests 2048 frames below its 4096-frame watermark.
        // Cover one more pump interval, including sent but unplayed frames.
        // This stays well below the SDK's 16384-frame queue capacity.
        let queued = accepted.checked_sub(played).ok_or(abi::INVALID_STATE)?;
        let mut todo = 7168u64.saturating_sub(queued) as usize;
        let mut block = [0.0; 1024];
        while todo > 0 {
            let frames = todo.min(block.len() / 2);
            super::mix_output(
                &s.channels,
                s.movie.clone(),
                &mut block[..frames * 2],
                accepted,
                played,
                true,
            )
            .map_err(|_| abi::CORE_ERROR)?;
            let status = unsafe { out.write.unwrap()(out.context, block.as_ptr(), frames) };
            if status != abi::OK {
                return Err(status);
            }
            todo -= frames;
            accepted += frames as u64;
        }
        let status = unsafe { out.flush.unwrap()(out.context) };
        if status != abi::OK {
            return Err(status);
        }
        Ok(())
    }

    // Pre-clock Manager only. Never run alongside an AudioOutputV1 producer.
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
