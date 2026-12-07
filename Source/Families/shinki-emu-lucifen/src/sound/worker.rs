use super::{AudioControl, Channels, output::Output};
use crate::movie::MovieAudio;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const BLOCK_FRAMES: usize = 512;
type MovieTrack = Arc<Mutex<MovieAudio>>;

#[derive(Default)]
struct State {
    suspended: AtomicBool,
    finish: AtomicBool,
    movie: Mutex<Option<MovieTrack>>,
}

pub(crate) struct Mixer {
    control: AudioControl,
    state: Arc<State>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Mixer {
    pub(crate) fn open(control: AudioControl, channels: Arc<Mutex<Channels>>) -> io::Result<Self> {
        let state = Arc::new(State::default());
        let (ready, result) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("lucifen-audio".into()).spawn({
            let control = control.clone();
            let state = state.clone();
            move || {
                let output = Output::open(&control);
                let _ = ready.send(
                    output
                        .as_ref()
                        .map(|_| ())
                        .map_err(|error| io::Error::new(error.kind(), error.to_string())),
                );
                mix(output?, &control, &channels, &state)
            }
        })?;
        let _ = control.worker.set(worker.thread().clone());
        let mixer = Self {
            control,
            state,
            worker: Some(worker),
        };
        result.recv().map_err(io::Error::other)??;
        Ok(mixer)
    }

    pub(crate) fn set_movie(&self, movie: Option<MovieTrack>) {
        *self.state.movie.lock().unwrap() = movie;
    }

    pub(crate) fn set_suspended(&self, suspended: bool) {
        self.state.suspended.store(suspended, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    pub(crate) fn check(&mut self) -> io::Result<()> {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            self.join()?;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.state.finish.store(true, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        self.join()
    }

    fn join(&mut self) -> io::Result<()> {
        self.worker.take().map_or(Ok(()), |worker| {
            worker
                .join()
                .map_err(|_| io::Error::other("Lucifen audio worker panicked"))?
        })
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.control.cancel();
        let _ = self.join();
    }
}

fn mix(
    mut output: Output,
    control: &AudioControl,
    channels: &Mutex<Channels>,
    state: &State,
) -> io::Result<()> {
    let mut samples = vec![0.0; BLOCK_FRAMES * 2];
    let mut tail = 0;
    while !control.stop.load(Ordering::Acquire) {
        let progress = output.progress()?;
        let finishing = state.finish.load(Ordering::Acquire);
        samples.fill(0.0);
        let can_mix = !finishing && !state.suspended.load(Ordering::Acquire);
        let mut active = {
            let mut channels = channels.lock().unwrap();
            channels.present(progress.played_frames);
            can_mix && channels.mix(&mut samples, progress.accepted_frames)
        };
        let movie = state.movie.lock().unwrap().clone();
        if let Some(movie) = movie {
            let mut movie = movie.lock().unwrap();
            movie.present(progress.played_frames);
            active |= can_mix && movie.mix(&mut samples, progress.accepted_frames)?;
        }
        if active {
            tail = progress.accepted_frames + BLOCK_FRAMES as u64;
            for sample in &mut samples {
                *sample = sample.clamp(-1.0, 1.0);
            }
        } else if progress.played_frames >= tail {
            if finishing {
                break;
            }
            thread::park_timeout(Duration::from_millis(4));
            continue;
        }
        let Some(recycled) = output.write(samples, &control.stop)? else {
            break;
        };
        samples = recycled;
    }
    Ok(())
}

#[cfg(all(test, not(target_env = "ohos")))]
mod tests {
    use super::*;
    use kira::{Frame, sound::static_sound::StaticSoundData};
    use std::time::Instant;

    #[test]
    fn clocked_worker_advances_during_vm_stall_and_cancels() {
        let channels = Arc::new(Mutex::new(Channels::default()));
        {
            let mut channels = channels.lock().unwrap();
            channels.resize(1);
            channels.load(
                0,
                Ok(StaticSoundData {
                    sample_rate: super::super::OUTPUT_RATE,
                    frames: vec![Frame::from_mono(0.25); 48_000].into(),
                    settings: Default::default(),
                    slice: None,
                }),
            );
            channels.start(0, true);
        }
        let mut control = AudioControl::default();
        control.null_device = true;
        let mixer = Mixer::open(control.clone(), channels.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let elapsed = {
                let channels = channels.lock().unwrap();
                channels.time_ms(channels.handle(0), false)
            };
            if elapsed >= 90 {
                break;
            }
            assert!(Instant::now() < deadline, "mixer did not progress");
            thread::sleep(Duration::from_millis(10));
        }
        let stop = Instant::now();
        control.cancel();
        drop(mixer);
        assert!(stop.elapsed() < Duration::from_millis(250));
    }
}
