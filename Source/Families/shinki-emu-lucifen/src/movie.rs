use shinki_emu_sdk::video::{
    AudioOutputFormat, DecodeCompletion, DecodedMediaPacket, PcmQueue, VideoLimits,
    stage_movie_file,
};
use std::{
    collections::VecDeque,
    io,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[cfg(target_arch = "wasm32")]
use shinki_emu_sdk::video::MpegProgramStreamDecoder;
#[cfg(not(target_arch = "wasm32"))]
use shinki_emu_sdk::video::VideoDecoderWorker;

const RATE: u32 = 48_000;
const DECODE_BATCH: usize = if cfg!(target_arch = "wasm32") { 6 } else { 16 };
const DECODE_BATCH_BYTES: usize = 32 * 1024 * 1024;
const VIDEO_QUEUE: usize = 32;
const VIDEO_QUEUE_BYTES: usize = 64 * 1024 * 1024;
const AUDIO_PACKET_BYTES: usize = 32 * 1024;
const AUDIO_BATCH_FRAMES: usize = DECODE_BATCH * AUDIO_PACKET_BYTES / (2 * size_of::<i16>());
pub(crate) const MAX_MOVIE_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct Movie {
    #[cfg(not(target_arch = "wasm32"))]
    decoder: VideoDecoderWorker,
    #[cfg(target_arch = "wasm32")]
    decoder: MpegProgramStreamDecoder,
    // Drop the decoder before its seekable source.
    #[cfg(target_arch = "wasm32")]
    _source: tempfile::NamedTempFile,
    #[cfg(target_arch = "wasm32")]
    audio_progress: Option<(u64, u32)>,
    frames: VecDeque<(u64, DecodedMediaPacket)>,
    video_bytes: usize,
    pub(crate) audio: Arc<Mutex<MovieAudio>>,
    start: Option<u32>,
    video_time_us: u64,
    waiting: bool,
    eof: bool,
    end_us: u64,
    playing: bool,
    pub(crate) rect: [i32; 4],
}

impl Movie {
    pub(crate) fn open(bytes: Vec<u8>, cache: PathBuf, rect: [i32; 4]) -> io::Result<Self> {
        let limits = VideoLimits {
            max_encoded_bytes: MAX_MOVIE_BYTES,
            max_audio_packet_bytes: AUDIO_PACKET_BYTES,
            max_video_frame_bytes: DECODE_BATCH_BYTES,
        };
        let format = AudioOutputFormat {
            sample_rate: RATE,
            channels: 2,
        };
        #[cfg(target_arch = "wasm32")]
        let (decoder, source) = {
            let _ = cache;
            let mut file = stage_movie_file(None, "lucifen-movie-")?;
            file.write_all(&bytes)?;
            file.flush()?;
            drop(bytes);
            let decoder = MpegProgramStreamDecoder::open(file.path(), limits, format)
                .map_err(io::Error::other)?;
            (decoder, file)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let decoder = VideoDecoderWorker::open_preferred_file(
            move |stop| {
                let result = (|| -> io::Result<_> {
                    std::fs::create_dir_all(&cache)?;
                    let mut file = stage_movie_file(Some(&cache), "lucifen-movie-")?;
                    for chunk in bytes.chunks(1024 * 1024) {
                        if stop.load(std::sync::atomic::Ordering::Acquire) {
                            return Err(io::Error::from(io::ErrorKind::Interrupted));
                        }
                        file.write_all(chunk)?;
                    }
                    Ok(file)
                })();
                result.map_err(|error| {
                    shinki_emu_sdk::CoreError::invalid("LUCIFEN_MOVIE_SOURCE", error.to_string())
                })
            },
            None,
            limits,
            Some(format),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            decoder,
            #[cfg(target_arch = "wasm32")]
            _source: source,
            #[cfg(target_arch = "wasm32")]
            audio_progress: None,
            frames: VecDeque::new(),
            video_bytes: 0,
            audio: Arc::new(Mutex::new(MovieAudio::default())),
            start: None,
            video_time_us: 0,
            waiting: false,
            eof: false,
            end_us: 0,
            playing: false,
            rect,
        })
    }

    pub(crate) fn poll_open(&mut self) -> io::Result<bool> {
        let completion = self.decoder.poll().map_err(io::Error::other)?;
        let Some(DecodeCompletion::Opened(info)) = completion else {
            return Ok(false);
        };
        if !info.has_video {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Lucifen movie has no video stream",
            ));
        }
        if info.has_audio {
            self.audio.lock().unwrap().pcm = Some(
                PcmQueue::new(RATE, 2, 1, 0, RATE as usize * 4, 64).map_err(io::Error::other)?,
            );
        }
        self.read_ahead()?;
        Ok(true)
    }

    pub(crate) fn play(&mut self) {
        self.playing = true;
    }

    pub(crate) fn playing(&self) -> bool {
        self.playing
    }

    pub(crate) fn set_volume(&mut self, value: i32) {
        let gain = value.clamp(0, 256);
        self.audio.lock().unwrap().volume = if gain == 0 {
            0.0
        } else {
            let db = -(17.2 * (1.0 - gain as f32 / 256.0)).powi(3) / 100.0;
            10.0_f32.powf(db / 20.0)
        };
    }

    pub(crate) fn advance(
        &mut self,
        now: u32,
        audio_enabled: bool,
    ) -> io::Result<Option<crate::Surface>> {
        let completion = self.decoder.poll().map_err(io::Error::other)?;
        if let Some(DecodeCompletion::Packets { packets, eof }) = completion {
            self.waiting = false;
            self.eof = eof;
            for packet in packets {
                match packet {
                    DecodedMediaPacket::Video { packet, bgra8 } => {
                        self.end_us = self
                            .end_us
                            .max(packet.pts_us.saturating_add(packet.duration_us));
                        self.video_bytes += bgra8.len();
                        self.frames.push_back((
                            packet.pts_us,
                            DecodedMediaPacket::Video { packet, bgra8 },
                        ));
                    }
                    DecodedMediaPacket::Audio { packet, samples } if audio_enabled => {
                        #[cfg(target_arch = "wasm32")]
                        {
                            self.end_us = self
                                .end_us
                                .max(packet.pts_us.saturating_add(packet.duration_us));
                        }
                        if let Some(pcm) = &mut self.audio.lock().unwrap().pcm {
                            pcm.push(packet, samples).map_err(io::Error::other)?;
                        }
                    }
                    DecodedMediaPacket::Audio { .. } => {}
                }
            }
        }
        let mut audio = self.audio.lock().unwrap();
        // A browser may stop requesting PCM while the owner still pumps.
        // Measure only unpaused time. Abandon stale sound for this movie
        // instead of pinning the decoder forever behind a full queue.
        #[cfg(target_arch = "wasm32")]
        if self.playing && audio_enabled && audio.has_pending() {
            match self.audio_progress {
                Some((pos, since)) if pos == audio.played_us => {
                    if now.wrapping_sub(since) >= 750 {
                        audio.pcm = None;
                        audio.submitted.clear();
                    }
                }
                _ => self.audio_progress = Some((audio.played_us, now)),
            }
        } else {
            self.audio_progress = None;
        }
        let audio_buffered = audio_enabled && audio.has_pending();
        if !self.playing
            || self.start.is_none() && self.frames.is_empty() && !audio_buffered && !self.eof
        {
            drop(audio);
            self.read_ahead()?;
            return Ok(None);
        }
        let start = *self.start.get_or_insert(now);
        let wall = u64::from(now.wrapping_sub(start)) * 1000;
        // MPEG program streams can deliver a full batch of video before the
        // first PCM packet. A stationary audio clock would keep the video queue
        // full and prevent the next demux request from reaching that packet.
        audio.playing = audio_enabled;
        let time = if audio_buffered {
            audio.played_us
        } else {
            wall
        }
        .max(self.video_time_us);
        drop(audio);
        self.video_time_us = time;
        let mut recent = None;
        while self.frames.front().is_some_and(|(pts, _)| *pts <= time) {
            if let Some((_, DecodedMediaPacket::Video { packet, bgra8 })) = self.frames.pop_front()
            {
                self.video_bytes -= bgra8.len();
                recent = Some((packet, bgra8));
            }
        }
        self.read_ahead()?;
        if self.eof
            && self.frames.is_empty()
            && time >= self.end_us
            && (!audio_enabled || !self.audio.lock().unwrap().has_pending())
        {
            self.playing = false;
            self.audio.lock().unwrap().playing = false;
        }
        recent
            .map(|(packet, bgra8)| {
                let pixels = bgra8
                    .try_into_vec()
                    .unwrap_or_else(|bytes| bytes.as_slice().to_vec());
                crate::Surface::from_bgra(packet.width, packet.height, pixels)
            })
            .transpose()
    }

    fn can_read(&self) -> bool {
        !self.eof
            && self.frames.len() <= VIDEO_QUEUE - DECODE_BATCH
            && self.video_bytes <= VIDEO_QUEUE_BYTES - DECODE_BATCH_BYTES
            && self
                .audio
                .lock()
                .unwrap()
                .pcm
                .as_ref()
                .is_none_or(|pcm| pcm.can_buffer(AUDIO_BATCH_FRAMES, DECODE_BATCH))
    }

    fn read_ahead(&mut self) -> io::Result<()> {
        if self.can_read() && !self.waiting {
            self.decoder
                .request_next(DECODE_BATCH, DECODE_BATCH_BYTES)
                .map_err(io::Error::other)?;
            self.waiting = true;
        }
        Ok(())
    }
}

pub(crate) struct MovieAudio {
    pcm: Option<PcmQueue>,
    scratch: Vec<f32>,
    submitted: VecDeque<MovieSpan>,
    played_us: u64,
    playing: bool,
    volume: f32,
}

struct MovieSpan {
    begin: u64,
    frames: u64,
    begin_us: u64,
    end_us: u64,
}

impl Default for MovieAudio {
    fn default() -> Self {
        Self {
            pcm: None,
            scratch: Vec::new(),
            submitted: VecDeque::new(),
            played_us: 0,
            playing: false,
            volume: 1.0,
        }
    }
}

impl MovieAudio {
    fn has_pending(&self) -> bool {
        !self.submitted.is_empty() || self.pcm.as_ref().is_some_and(|pcm| !pcm.is_empty())
    }

    pub(crate) fn present(&mut self, played: u64) {
        while let Some(span) = self.submitted.front() {
            let frames = played.saturating_sub(span.begin);
            if frames == 0 {
                break;
            }
            if frames < span.frames {
                self.played_us = span.begin_us + frames * 1_000_000 / u64::from(RATE);
                break;
            }
            self.played_us = span.end_us;
            self.submitted.pop_front();
        }
    }

    pub(crate) fn mix(&mut self, output: &mut [f32], submitted: u64) -> io::Result<bool> {
        let Some(pcm) = self
            .pcm
            .as_mut()
            .filter(|pcm| self.playing && !pcm.is_empty())
        else {
            return Ok(false);
        };
        self.scratch.resize(output.len(), 0.0);
        self.scratch.fill(0.0);
        let begin_us = pcm.position_us();
        let result = pcm.mix_into(&mut self.scratch).map_err(io::Error::other)?;
        if result.advanced_frames == 0 {
            return Ok(false);
        }
        self.submitted.push_back(MovieSpan {
            begin: submitted,
            frames: result.advanced_frames as u64,
            begin_us,
            end_us: result.position_us,
        });
        for (sample, movie) in output.iter_mut().zip(&self.scratch) {
            *sample += *movie * self.volume;
        }
        Ok(true)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the synthetic RGB + pulsed MP2 clip via LUCIFEN_TEST_MPEG"]
    fn synthetic_movie_drains_and_reopens() {
        let clip = std::fs::read(std::env::var_os("LUCIFEN_TEST_MPEG").unwrap()).unwrap();
        let cache = tempfile::tempdir().unwrap();
        for gain in [256, 0] {
            let mut movie =
                Movie::open(clip.clone(), cache.path().into(), [40, 30, 280, 150]).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !movie.poll_open().unwrap() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            movie.set_volume(gain);
            movie.play();
            let mut colors = Vec::new();
            let mut peak = 0.0_f32;
            for tick in 0..800 {
                if let Some(frame) = movie.advance(tick * 10, true).unwrap() {
                    let pixel = &frame.pixels()[..3];
                    let color = (0..3).max_by_key(|&i| pixel[i]).unwrap();
                    if colors.last() != Some(&color) {
                        colors.push(color);
                    }
                }
                let mut out = [0.125; 960];
                {
                    let mut audio = movie.audio.lock().unwrap();
                    let submitted = u64::from(tick) * 480;
                    audio.present(submitted);
                    audio.mix(&mut out, submitted).unwrap();
                }
                for sample in out {
                    peak = peak.max((sample - 0.125).abs());
                }
                if !movie.playing() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(!movie.playing());
            assert_eq!(colors, [0, 1, 2]);
            assert_eq!(peak > 0.04, gain > 0, "peak {peak}");
            assert!(!movie.audio.lock().unwrap().has_pending());
        }
    }
    #[test]
    #[ignore = "requires LUCIFEN_TEST_MPEG with a sibling .lpk script fixture"]
    fn synthetic_movie_script_returns_to_display() {
        use shinki_emu_sdk::runtime::{KeyState, PointerButton, RuntimeEvent};
        use std::time::{Duration, Instant};
        let root = tempfile::tempdir().unwrap();
        std::fs::copy(
            PathBuf::from(std::env::var_os("LUCIFEN_TEST_MPEG").unwrap()).with_extension("lpk"),
            root.path().join("script.lpk"),
        )
        .unwrap();
        let mut host = crate::Host::open(root.path()).unwrap();
        let mut control = crate::sound::AudioControl::default();
        control.null_device = true;
        host.configure_audio(control);
        assert_eq!(host.display_size(), (320, 180));
        let mut colors = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut pressed = false;
        while Instant::now() < deadline {
            host.advance(2048).unwrap();
            let Some(frame) = host.graphics().presented() else {
                continue;
            };
            let pixel = |x: usize, y: usize| &frame.pixels()[(320 * y + x) * 4..][..3];
            let center = pixel(160, 90);
            if center == [192, 128, 64] {
                assert_eq!(colors, [0, 1, 2]);
                return;
            }
            if center == [64, 128, 192] {
                host.receive_input(vec![RuntimeEvent::PointerButton {
                    button: PointerButton::Primary,
                    state: if pressed {
                        KeyState::Released
                    } else {
                        KeyState::Pressed
                    },
                }]);
                pressed = true;
            } else if center.iter().any(|v| *v > 200) {
                let channel = (0..3).max_by_key(|&i| center[i]).unwrap();
                if colors.last() != Some(&channel) {
                    assert_eq!(pixel(39, 90), [64, 128, 192]);
                    assert_eq!(pixel(40, 90), center);
                    assert_eq!(pixel(279, 90), center);
                    assert_eq!(pixel(280, 90), [64, 128, 192]);
                    colors.push(channel);
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        panic!("missing script return, colors {colors:?}");
    }
}
