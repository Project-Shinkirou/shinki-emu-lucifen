use std::io;

pub struct ConfigChoice<'a> {
    pub bank: u8,
    pub offset: u32,
    pub title: &'a [u8],
    pub choices: Vec<&'a [u8]>,
}

/// Read the engine's extended configuration labels and enumerated values.
pub fn read_config_choices(mut data: &[u8]) -> io::Result<Vec<ConfigChoice<'_>>> {
    let header = take(&mut data, 4)?;
    if !matches!(header, b"CCI0" | b"CCI2") {
        return Err(invalid());
    }
    let groups = word(&mut data)?;
    let mut result = Vec::new();
    for _ in 0..groups {
        text(&mut data)?;
        let count = word(&mut data)?;
        for _ in 0..count {
            let bank = take(&mut data, 2)?[0];
            let offset = word(&mut data)?;
            take(&mut data, 1)?;
            let title = text(&mut data)?;
            take(&mut data, 5)?;
            let choice_count = word(&mut data)?;
            let mut choices = Vec::new();
            for _ in 0..choice_count {
                choices.push(text(&mut data)?);
            }
            text(&mut data)?;
            result.push(ConfigChoice {
                bank,
                offset,
                title,
                choices,
            });
        }
    }
    if !data.is_empty() {
        return Err(invalid());
    }
    Ok(result)
}

fn text<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let length = word(data)? as usize;
    let entry = take(data, length)?;
    if entry.is_empty() {
        return Ok(entry);
    }
    entry.strip_suffix(&[0]).ok_or_else(invalid)
}

fn word(data: &mut &[u8]) -> io::Result<u32> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()))
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> io::Result<&'a [u8]> {
    let (part, rest) = data.split_at_checked(length).ok_or_else(invalid)?;
    *data = rest;
    Ok(part)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Lucifen extended configuration",
    )
}
