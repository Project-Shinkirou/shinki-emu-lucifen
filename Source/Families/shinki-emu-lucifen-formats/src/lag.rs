use crate::sob::word;
use std::{io, ops::Range};

#[derive(Clone, Copy)]
pub struct AnimationFrame {
    pub image: usize,
    pub milliseconds: u32,
    pub x: i16,
    pub y: i16,
}

pub struct Lag {
    data: Vec<u8>,
    sequences: Vec<Vec<AnimationFrame>>,
    images: Vec<Range<usize>>,
}

pub struct Lad<'a> {
    pub header: [u8; 12],
    pub sequences: Vec<Vec<AnimationFrame>>,
    pub names: Vec<&'a [u8]>,
}

impl<'a> Lad<'a> {
    pub fn parse(data: &'a [u8]) -> io::Result<Self> {
        let mut data = data.strip_prefix(b"LAD\0").ok_or_else(invalid)?;
        let header: [u8; 12] = take(&mut data, 12)?.try_into().unwrap();
        let sequences = half(&header, 6).unwrap() as usize;
        let extra = word(take(&mut data, 4)?, 0).unwrap() as usize;
        take(&mut data, extra)?;
        let frames = word(take(&mut data, 4)?, 0).unwrap() as usize;
        let records = take(&mut data, frames.checked_mul(16).ok_or_else(invalid)?)?;
        let names = word(take(&mut data, 4)?, 0).unwrap() as usize;
        let mut images = Vec::new();
        for _ in 0..names {
            let length = half(take(&mut data, 2)?, 0).unwrap() as usize;
            let name = take(&mut data, length)?;
            let name = name.split(|&byte| byte == 0).next().unwrap_or_default();
            if name.is_empty() {
                return Err(invalid());
            }
            images.push(name);
            take(&mut data, 4)?;
        }
        if sequences == 0 || sequences > frames + 1 {
            return Err(invalid());
        }
        let mut timeline = vec![Vec::new()];
        for record in records.chunks_exact(16) {
            let image = word(record, 0).unwrap() as i32;
            let milliseconds = word(record, 4).unwrap();
            if image < 0 && milliseconds == 0 {
                if timeline.len() == sequences {
                    break;
                }
                timeline.push(Vec::new());
            } else if (image as usize) < images.len() {
                timeline.last_mut().unwrap().push(AnimationFrame {
                    image: image as usize,
                    milliseconds,
                    x: half(record, 8).unwrap() as i16,
                    y: half(record, 10).unwrap() as i16,
                });
            } else {
                return Err(invalid());
            }
        }
        if timeline.len() != sequences {
            return Err(invalid());
        }
        Ok(Self {
            header,
            sequences: timeline,
            names: images,
        })
    }
}

fn take<'a>(bytes: &mut &'a [u8], size: usize) -> io::Result<&'a [u8]> {
    let (part, rest) = bytes.split_at_checked(size).ok_or_else(invalid)?;
    *bytes = rest;
    Ok(part)
}

impl Lag {
    pub fn from_named_frames(
        sequences: Vec<Vec<AnimationFrame>>,
        images: Vec<Vec<u8>>,
    ) -> io::Result<Self> {
        let mut data = Vec::new();
        let mut ranges = Vec::with_capacity(images.len());
        for image in images {
            let start = data.len();
            let end = start
                .checked_add(image.len())
                .filter(|&end| end <= 128 * 1024 * 1024)
                .ok_or_else(invalid)?;
            data.extend(image);
            ranges.push(start..end);
        }
        Ok(Self {
            data,
            sequences,
            images: ranges,
        })
    }

    pub fn parse(data: Vec<u8>) -> io::Result<Self> {
        if !data.starts_with(b"LAG\0") {
            return Err(invalid());
        }
        let sequence_count = half(&data, 10).ok_or_else(invalid)? as usize;
        let extra = word(&data, 16).ok_or_else(invalid)? as usize;
        let timeline = 20usize.checked_add(extra).ok_or_else(invalid)?;
        let frames = word(&data, timeline).ok_or_else(invalid)? as usize;
        let timeline = timeline + 4;
        let bytes = frames.checked_mul(16).ok_or_else(invalid)?;
        let (records, image_table) = data
            .get(timeline..)
            .and_then(|data| data.split_at_checked(bytes))
            .ok_or_else(invalid)?;
        let images = word(image_table, 0).ok_or_else(invalid)? as usize;
        let table_size = images.checked_mul(12).ok_or_else(invalid)?;
        let image_records = image_table
            .get(4..)
            .and_then(|table| table.get(..table_size))
            .ok_or_else(invalid)?;
        let images = image_records
            .chunks_exact(12)
            .map(|record| {
                let size = word(record, 0).unwrap() as usize;
                let offset = word(record, 4).unwrap() as usize;
                let limit = offset
                    .checked_add(size)
                    .filter(|&end| end <= data.len())
                    .ok_or_else(invalid)?;
                Ok(offset..limit)
            })
            .collect::<io::Result<Vec<_>>>()?;
        if sequence_count == 0 || sequence_count > frames + 1 {
            return Err(invalid());
        }
        let mut sequences = vec![Vec::new()];
        for record in records.chunks_exact(16) {
            let image = word(record, 0).unwrap();
            if image == u32::MAX {
                if sequences.len() == sequence_count {
                    break;
                }
                sequences.push(Vec::new());
                continue;
            }
            if image as usize >= images.len() {
                return Err(invalid());
            }
            sequences.last_mut().unwrap().push(AnimationFrame {
                image: image as usize,
                milliseconds: word(record, 4).unwrap(),
                x: half(record, 8).unwrap() as i16,
                y: half(record, 10).unwrap() as i16,
            });
        }
        if sequences.len() != sequence_count {
            return Err(invalid());
        }
        Ok(Self {
            data,
            sequences,
            images,
        })
    }

    pub fn sequence(&self, index: usize) -> Option<&[AnimationFrame]> {
        self.sequences.get(index).map(Vec::as_slice)
    }

    pub fn image(&self, index: usize) -> Option<&[u8]> {
        self.images
            .get(index)
            .map(|range| &self.data[range.clone()])
    }
}

fn half(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Lucifen LAG animation")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lad_resolves_named_frames_into_the_shared_player_format() {
        let mut bytes = b"LAD\0".to_vec();
        let mut header = [0; 12];
        header[6] = 1;
        bytes.extend_from_slice(&header);
        for word in [0, 2, 0, 80, 0, 0, u32::MAX, 0, 0, 0, 1] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let name = b"mouth.elg\0";
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(&[0; 4]);

        let lad = Lad::parse(&bytes).unwrap();
        assert_eq!(lad.header, header);
        assert_eq!(lad.names, [b"mouth.elg"]);
        assert_eq!(lad.sequences[0][0].milliseconds, 80);
        let clip = Lag::from_named_frames(lad.sequences, vec![vec![4, 7]]).unwrap();
        assert_eq!(
            clip.image(clip.sequence(0).unwrap()[0].image),
            Some(&[4, 7][..])
        );
        assert!(Lad::parse(&bytes[..bytes.len() - 1]).is_err());
    }
}
