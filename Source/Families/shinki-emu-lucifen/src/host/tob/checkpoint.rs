use super::{Host, TobExecution};
use crate::Vm;
use serde::{Deserialize, Serialize};
use std::io;

const MAGIC: &[u8; 4] = b"LTB1";
const MAX_CHECKPOINT_BYTES: usize = 4 * 1024 * 1024;
const MAX_EVENTS: usize = 65_536;
const MAX_REPLAY_STEPS: usize = 1_000_000;

pub(in crate::host) type TobVariables = [Vec<u8>; 2];

#[derive(Debug, Serialize, Deserialize)]
struct Position {
    scene: String,
    offset: usize,
}

impl Position {
    fn matches(&self, scene: &str, offset: usize) -> bool {
        self.scene == scene && self.offset == offset
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    position: Position,
    ordinal: u32,
    line: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event {
    Predicate { position: Position, passed: bool },
    Choice { position: Position, index: i32 },
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    root: String,
    entry: TobVariables,
    events: Vec<Event>,
    marker: Marker,
}

pub(in crate::host) struct TobHistory {
    root: String,
    entry: TobVariables,
    events: Vec<Event>,
    ordinal: u32,
    marker: Option<Marker>,
    overflowed: bool,
}

impl TobHistory {
    pub(in crate::host) fn begin(root: String, entry: TobVariables) -> Self {
        Self {
            root,
            entry,
            events: Vec::new(),
            ordinal: 0,
            marker: None,
            overflowed: false,
        }
    }

    pub(in crate::host) fn variables(vm: &Vm) -> io::Result<TobVariables> {
        Ok([vm.persistent_variables(1)?, vm.persistent_variables(2)?])
    }

    pub(in crate::host) fn can_save(&self) -> bool {
        self.marker.is_some() && !self.overflowed
    }

    pub(in crate::host) fn checkpoint(&self) -> io::Result<Option<Vec<u8>>> {
        let Some(marker) = self.marker.as_ref().filter(|_| !self.overflowed) else {
            return Ok(None);
        };
        #[derive(Serialize)]
        struct BorrowedCheckpoint<'a> {
            root: &'a str,
            entry: &'a TobVariables,
            events: &'a [Event],
            marker: &'a Marker,
        }
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(
            &mut bytes,
            &BorrowedCheckpoint {
                root: &self.root,
                entry: &self.entry,
                events: &self.events,
                marker,
            },
        )?;
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(invalid("Lucifen TOB checkpoint exceeds the save limit"));
        }
        Ok(Some(bytes))
    }

    fn record(&mut self, event: Event) {
        if self.events.len() == MAX_EVENTS {
            self.overflowed = true;
        } else {
            self.events.push(event);
        }
    }

    fn begin_line(&mut self, scene: &str, offset: usize, line: u32) {
        self.ordinal = self.ordinal.saturating_add(1);
        self.marker = Some(Marker {
            position: Position {
                scene: scene.to_owned(),
                offset,
            },
            ordinal: self.ordinal,
            line,
        });
    }
}

pub(in crate::host) struct TobRestore {
    checkpoint: Checkpoint,
    final_variables: TobVariables,
    next_event: usize,
    ordinal: u32,
    steps: usize,
}

impl TobRestore {
    pub(in crate::host) fn is_checkpoint(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC)
    }

    pub(in crate::host) fn decode(
        bytes: &[u8],
        final_variables: TobVariables,
    ) -> io::Result<Option<Self>> {
        let Some(data) = bytes.strip_prefix(MAGIC) else {
            return Ok(None);
        };
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(invalid("Lucifen TOB checkpoint exceeds the save limit"));
        }
        let checkpoint: Checkpoint = serde_json::from_slice(data)?;
        if checkpoint.root.is_empty()
            || checkpoint.marker.position.scene.is_empty()
            || checkpoint.marker.ordinal == 0
            || checkpoint.events.len() > MAX_EVENTS
        {
            return Err(invalid("invalid Lucifen TOB checkpoint"));
        }
        Ok(Some(Self {
            checkpoint,
            final_variables,
            next_event: 0,
            ordinal: 0,
            steps: 0,
        }))
    }

    pub(in crate::host) fn root_scene(&self) -> &str {
        &self.checkpoint.root
    }

    pub(in crate::host) fn apply_entry(&self, vm: &mut Vm) -> io::Result<()> {
        Self::apply(vm, &self.checkpoint.entry)
    }

    fn apply(vm: &mut Vm, variables: &TobVariables) -> io::Result<()> {
        vm.restore_variables(&variables[0], 1)?;
        vm.restore_variables(&variables[1], 2)
    }

    pub(in crate::host) fn advance_step(&mut self) -> io::Result<()> {
        self.steps += 1;
        if self.steps > MAX_REPLAY_STEPS {
            return Err(invalid(
                "Lucifen TOB restore could not reach the saved line",
            ));
        }
        Ok(())
    }

    fn event(&mut self) -> io::Result<&Event> {
        let event = self
            .checkpoint
            .events
            .get(self.next_event)
            .ok_or_else(|| invalid("missing Lucifen TOB replay event"))?;
        self.next_event += 1;
        Ok(event)
    }

    fn complete(self, vm: &mut Vm) -> io::Result<TobHistory> {
        Self::apply(vm, &self.final_variables)?;
        let Checkpoint {
            root,
            entry,
            events,
            marker,
        } = self.checkpoint;
        Ok(TobHistory {
            root,
            entry,
            events,
            ordinal: marker.ordinal,
            marker: Some(marker),
            overflowed: false,
        })
    }
}

impl TobExecution {
    pub(super) fn checkpoint_predicate(
        &self,
        host: &mut Host,
        offset: usize,
        passed: bool,
    ) -> io::Result<bool> {
        if let Some(replay) = &mut host.tob_restore {
            if let Event::Predicate { position, passed } = replay.event()?
                && position.matches(&self.name, offset)
            {
                return Ok(*passed);
            }
            return Err(invalid(
                "Lucifen TOB predicate does not match its checkpoint",
            ));
        }
        if let Some(history) = &mut host.tob_history {
            history.record(Event::Predicate {
                position: Position {
                    scene: self.name.clone(),
                    offset,
                },
                passed,
            });
        }
        Ok(passed)
    }

    pub(super) fn record_choice(&self, host: &mut Host, index: i32) {
        if let Some(history) = &mut host.tob_history {
            history.record(Event::Choice {
                position: Position {
                    scene: self.name.clone(),
                    offset: self.offset,
                },
                index,
            });
        }
    }

    pub(super) fn replay_choice(&mut self, host: &mut Host) -> io::Result<()> {
        let replay = host
            .tob_restore
            .as_mut()
            .expect("replay choice during a TOB restore");
        let index = if let Event::Choice { position, index } = replay.event()?
            && position.matches(&self.name, self.offset)
        {
            *index
        } else {
            return Err(invalid("Lucifen TOB choice does not match its checkpoint"));
        };
        self.apply_replayed_choice(host, index)
    }

    pub(super) fn checkpoint_line(&self, host: &mut Host, line: u32) -> io::Result<()> {
        if let Some(replay) = &mut host.tob_restore {
            replay.ordinal += 1;
            let marker = &replay.checkpoint.marker;
            if replay.ordinal < marker.ordinal {
                return Ok(());
            }
            if marker.line != line
                || !marker.position.matches(&self.name, self.offset)
                || replay.next_event != replay.checkpoint.events.len()
            {
                return Err(invalid("Lucifen TOB saved line does not match the replay"));
            }
            let replay = host.tob_restore.take().expect("active TOB restore");
            host.tob_history = Some(replay.complete(host.game.vm_mut())?);
        } else if let Some(history) = &mut host.tob_history {
            history.begin_line(&self.name, self.offset, line);
        }
        Ok(())
    }

    pub(super) fn finish_checkpoint_line(host: &mut Host) {
        if let Some(history) = &mut host.tob_history {
            history.marker = None;
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tob_checkpoint_round_trips_route_and_exact_dialogue_position() {
        let mut history = TobHistory::begin("50_1".into(), [vec![1], vec![2]]);
        assert!(history.checkpoint().unwrap().is_none());
        history.begin_line("50_1", 128, 2);
        history.record(Event::Choice {
            position: Position {
                scene: "50_1".into(),
                offset: 128,
            },
            index: 2,
        });
        history.begin_line("11_1a", 347, 6);

        let bytes = history.checkpoint().unwrap().unwrap();
        let mut restore = TobRestore::decode(&bytes, [vec![3], vec![4]])
            .unwrap()
            .unwrap();
        assert_eq!(restore.root_scene(), "50_1");
        assert_eq!(restore.checkpoint.entry, [vec![1], vec![2]]);
        assert_eq!(restore.final_variables, [vec![3], vec![4]]);
        assert_eq!(restore.checkpoint.marker.ordinal, 2);
        assert_eq!(restore.checkpoint.marker.line, 6);
        assert!(restore.checkpoint.marker.position.matches("11_1a", 347));
        assert!(matches!(
            restore.event().unwrap(),
            Event::Choice { position, index: 2 } if position.matches("50_1", 128)
        ));
        assert!(restore.event().is_err());
        assert!(
            TobRestore::decode(b"original checkpoint", [Vec::new(), Vec::new()])
                .unwrap()
                .is_none()
        );
    }
}
