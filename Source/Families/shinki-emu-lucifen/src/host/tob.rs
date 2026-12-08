use super::Host;
use shinki_emu_lucifen_formats::{TobOperand, TobProgram, TobQualifier, TobRecord, TobRecordKind};
use std::{collections::BTreeSet, io};

pub(super) struct TobExecution {
    name: String,
    stream: Box<[u8]>,
    boundaries: BTreeSet<usize>,
    offset: usize,
}

impl TobExecution {
    pub(super) fn new(name: String, stream: &[u8], mut boundaries: BTreeSet<usize>) -> Self {
        boundaries.insert(stream.len() - 1);
        Self {
            name,
            stream: stream.into(),
            boundaries,
            offset: 0,
        }
    }

    pub(super) fn advance(&mut self, host: &mut Host) -> io::Result<bool> {
        let position = self.offset;
        let Some((record, next)) = TobRecord::read(&self.stream, position)? else {
            return Ok(false);
        };
        self.offset = next;
        let TobRecordKind::Command(command) = record.kind else {
            let detail = match record.kind {
                TobRecordKind::Statement { .. } => "inline statement",
                TobRecordKind::Text(_) => "dialogue text",
                TobRecordKind::Command(_) => unreachable!(),
            };
            return Err(self.unsupported(position, detail));
        };
        let operands = command.operands()?;
        if let TobQualifier::Embedded { first, second } = command.qualifier
            && !host
                .game
                .vm_mut()
                .execute_tob_expression(TobProgram::expression(first, second))?
        {
            return Ok(true);
        }
        match (command.opcode, operands.as_slice()) {
            (0, [TobOperand::Integer(target)])
                if matches!(command.qualifier, TobQualifier::Embedded { .. }) =>
            {
                let offset = usize::try_from(*target)
                    .ok()
                    .filter(|offset| self.boundaries.contains(offset))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "Lucifen TOB0 scene {} has an invalid branch at {position}",
                                self.name
                            ),
                        )
                    })?;
                self.offset = offset;
            }
            (4, [TobOperand::Embedded { first, second }])
                if matches!(command.qualifier, TobQualifier::None) =>
            {
                host.game
                    .vm_mut()
                    .execute_tob_expression(TobProgram::expression(first, second))?;
            }
            (18, [TobOperand::Bytes(caption)])
                if matches!(command.qualifier, TobQualifier::None) =>
            {
                let caption = caption.split(|&byte| byte == 0).next().unwrap_or_default();
                let limit = host.encoded_prefix_length(caption, host.slot_chapter.len() - 1);
                host.slot_chapter.fill(0);
                host.slot_chapter[..limit].copy_from_slice(&caption[..limit]);
            }
            (opcode, _) => return Err(self.unsupported(position, &format!("command {opcode}"))),
        }
        Ok(true)
    }

    fn unsupported(&self, offset: usize, detail: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "unsupported Lucifen TOB0 {detail} in {} at offset {offset}",
                self.name
            ),
        )
    }
}
