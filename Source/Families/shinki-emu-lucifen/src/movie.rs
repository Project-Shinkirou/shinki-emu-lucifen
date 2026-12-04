use shinki_emu_sdk::video::{
    DecodeCompletion, DecodedMediaPacket, FfmpegAudioOutputFormat, FfmpegStreamLimits, PcmQueue,
    VideoDecoderWorker, stage_movie_file,
};
use std::{collections::VecDeque, io, io::Write, path::PathBuf, sync::atomic::Ordering};

const RATE: u32 = 48_000;
const DECODE_BATCH: usize = 16;
const DECODE_BATCH_BYTES: usize = 32 * 1024 * 1024;
const VIDEO_QUEUE: usize = 32;
const VIDEO_QUEUE_BYTES: usize = 64 * 1024 * 1024;
const AUDIO_PACKET_BYTES: usize = 32 * 1024;
const AUDIO_BATCH_FRAMES: usize = DECODE_BATCH * AUDIO_PACKET_BYTES / (2 * size_of::<i16>());
pub(crate) const MAX_MOVIE_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct Movie {
    decoder: VideoDecoderWorker,
    frames: VecDeque<(u64, DecodedMediaPacket)>,
    video_bytes: usize,
    pcm: Option<PcmQueue>,
    audio_scratch: Vec<f32>,
    start: Option<u32>,
    video_time_us: u64,
    waiting: bool,
    eof: bool,
    end_us: u64,
    playing: bool,
    volume: f32,
    pub(crate) rect: [i32; 4],
}

impl Movie {
    pub(crate) fn open(bytes: Vec<u8>, cache: PathBuf, rect: [i32; 4]) -> io::Result<Self> {
        let decoder = VideoDecoderWorker::open_file(
            move |stop| {
                let result = (|| -> io::Result<_> {
                    std::fs::create_dir_all(&cache)?;
                    let mut file = stage_movie_file(Some(&cache), "lucifen-movie-")?;
                    for chunk in bytes.chunks(1024 * 1024) {
                        if stop.load(Ordering::Acquire) {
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
            FfmpegStreamLimits {
                max_audio_packet_bytes: AUDIO_PACKET_BYTES,
                max_video_frame_bytes: DECODE_BATCH_BYTES,
                ..FfmpegStreamLimits::default()
            },
            Some(FfmpegAudioOutputFormat {
                sample_rate: RATE,
                channels: 2,
            }),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            decoder,
            frames: VecDeque::new(),
            video_bytes: 0,
            pcm: None,
            audio_scratch: Vec::new(),
            start: None,
            video_time_us: 0,
            waiting: false,
            eof: false,
            end_us: 0,
            playing: false,
            volume: 1.0,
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
            self.pcm = Some(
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
        self.volume = if gain == 0 {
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
                        if let Some(pcm) = &mut self.pcm {
                            pcm.push(packet, samples).map_err(io::Error::other)?;
                        }
                    }
                    DecodedMediaPacket::Audio { .. } => {}
                }
            }
        }
        let audio_buffered = audio_enabled && self.pcm.as_ref().is_some_and(|pcm| !pcm.is_empty());
        if !self.playing
            || self.start.is_none() && self.frames.is_empty() && !audio_buffered && !self.eof
        {
            self.read_ahead()?;
            return Ok(None);
        }
        let start = *self.start.get_or_insert(now);
        let wall = u64::from(now.wrapping_sub(start)) * 1000;
        // MPEG program streams can deliver a full batch of video before the
        // first PCM packet. A stationary audio clock would keep the video queue
        // full and prevent the next demux request from reaching that packet.
        let time = self
            .pcm
            .as_ref()
            .filter(|_| audio_buffered)
            .map_or(wall, PcmQueue::position_us)
            .max(self.video_time_us);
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
            && self
                .pcm
                .as_ref()
                .is_none_or(|pcm| !audio_enabled || pcm.is_empty())
        {
            self.playing = false;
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

    pub(crate) fn has_audio(&self) -> bool {
        self.playing && self.start.is_some() && self.pcm.as_ref().is_some_and(|pcm| !pcm.is_empty())
    }

    pub(crate) fn mix(&mut self, output: &mut [f32]) -> io::Result<()> {
        if self.has_audio() {
            self.audio_scratch.clear();
            self.audio_scratch.resize(output.len(), 0.0);
            self.pcm
                .as_mut()
                .unwrap()
                .mix_into(&mut self.audio_scratch)
                .map_err(io::Error::other)?;
            for (sample, movie) in output.iter_mut().zip(&self.audio_scratch) {
                *sample += *movie * self.volume;
            }
        }
        Ok(())
    }
}
