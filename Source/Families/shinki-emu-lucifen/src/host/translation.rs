use crate::dialogue::MessageReveal;
use shinki_emu_abi as abi;
use shinki_emu_sdk::native::async_text::{AsyncTextClient, PendingReplacement};
use shinki_emu_sdk::{
    native::ServiceContext,
    runtime::{MAX_SYMBOL_BYTES, MAX_TEXT_BYTES},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_ITEMS: usize = 128;
const MAX_BATCH_BYTES: usize = 1024 * 1024;
const WAIT_LIMIT: Duration = Duration::from_secs(30);

pub(crate) struct Translation {
    client: AsyncTextClient,
    request_id: u64,
    pending: Option<Pending>,
}

type Line = (MessageReveal, String);

struct Pending {
    line: Line,
    request: PendingReplacement,
    started: Instant,
    indices: Vec<Option<usize>>,
}

impl Translation {
    pub(crate) fn new(services: Arc<ServiceContext>, sink: abi::AsyncTextServiceV1) -> Self {
        Self {
            // SAFETY: native open validates the table and joins this worker before close.
            client: unsafe { AsyncTextClient::new(services, sink) }
                .expect("validated async service")
                .acknowledge_invalid(),
            request_id: 0,
            pending: None,
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn submit(&mut self, line: Line) -> Option<Line> {
        let (reveal, speaker) = &line;
        let source: Vec<_> = reveal
            .segments()
            .map(|text| (abi::TEXT_DIALOGUE, text))
            .chain([(abi::TEXT_SPEAKER, speaker.as_str())])
            .take(MAX_ITEMS + 1)
            .collect();
        if source.len() > MAX_ITEMS
            || source
                .iter()
                .any(|&(kind, text)| text.len() > item_limit(kind))
        {
            return Some(line);
        }
        let mut items = Vec::new();
        let mut indices = Vec::new();
        for (kind, text) in source {
            if text.trim().is_empty() {
                indices.push(None);
                continue;
            }
            indices.push(Some(items.len()));
            items.push((kind, text));
        }
        let total = items.iter().map(|(_, s)| s.len()).sum::<usize>();
        if total == 0 || total > MAX_BATCH_BYTES || self.client.services().is_cancelled() {
            return Some(line);
        }
        let Some(id) = self.request_id.checked_add(1) else {
            return Some(line);
        };
        self.request_id = id;
        let Ok(request) = self.client.submit(id, &items) else {
            return Some(line);
        };
        self.pending = Some(Pending {
            line,
            request,
            started: Instant::now(),
            indices,
        });
        None
    }
    pub(super) fn poll(&mut self, skip: bool) -> Option<Line> {
        let mut p = self.pending.take()?;
        if !skip && p.started.elapsed() < WAIT_LIMIT {
            match self.client.poll(&mut p.request) {
                Ok(None) => {
                    self.pending = Some(p);
                    return None;
                }
                Ok(Some(values)) => {
                    let (&speaker, indices) = p.indices.split_last()?;
                    let segments: Vec<_> = indices
                        .iter()
                        .map(|index| index.map(|i| values[i].clone()))
                        .collect();
                    p.line.0.replace_segments(&segments);
                    if let Some(i) = speaker {
                        p.line.1 = values[i].clone();
                    }
                    return Some(p.line);
                }
                Err(_) => {}
            }
        }
        self.client.cancel(&mut p.request);
        Some(p.line)
    }
}
impl Drop for Translation {
    fn drop(&mut self) {
        if let Some(p) = &mut self.pending {
            self.client.cancel(&mut p.request)
        }
    }
}
fn item_limit(kind: u32) -> usize {
    if kind == abi::TEXT_SPEAKER {
        MAX_SYMBOL_BYTES
    } else {
        MAX_TEXT_BYTES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogue::Packet;
    use std::{
        ffi::c_void,
        sync::atomic::{AtomicBool, AtomicU64},
    };

    #[derive(Default)]
    struct Mock {
        submitted: Vec<(u32, String)>,
        ready: bool,
        cancelled: usize,
        acknowledged: usize,
    }

    unsafe extern "C" fn submit(
        context: *mut c_void,
        request: *const abi::TextRequest,
        _: *mut abi::Error,
    ) -> abi::Status {
        let (mock, request) = unsafe { (&mut *context.cast::<Mock>(), &*request) };
        let items = unsafe { std::slice::from_raw_parts(request.items, request.item_count) };
        mock.submitted = items
            .iter()
            .map(|item| {
                let text = unsafe { item.text.text(MAX_TEXT_BYTES) }.unwrap();
                (item.kind, text.to_owned())
            })
            .collect();
        abi::OK
    }

    unsafe extern "C" fn poll(
        context: *mut c_void,
        _: u64,
        _: u64,
        _: u64,
        result: *mut abi::TextResult,
        _: *mut abi::Error,
    ) -> abi::Status {
        let mock = unsafe { &*context.cast::<Mock>() };
        if !mock.ready {
            return abi::PENDING;
        }
        let result = unsafe { &mut *result };
        let translated = ["新しい文", "第二句。", "旅人"];
        result.item_count = translated.len();
        result.byte_count = translated.iter().map(|text| text.len()).sum();
        if result.byte_count > result.byte_capacity || result.item_count > result.item_capacity {
            return abi::CAPACITY;
        }
        let mut offset = 0;
        for (index, text) in translated.iter().enumerate() {
            unsafe {
                result
                    .bytes
                    .add(offset)
                    .copy_from_nonoverlapping(text.as_ptr(), text.len());
                result.items.add(index).write(abi::TextRange {
                    id: index as u64 + 1,
                    offset,
                    len: text.len(),
                });
            }
            offset += text.len();
        }
        abi::OK
    }

    unsafe extern "C" fn cancel(context: *mut c_void, _: u64, _: u64, _: u64) -> abi::Status {
        unsafe { &mut *context.cast::<Mock>() }.cancelled += 1;
        abi::OK
    }

    unsafe extern "C" fn acknowledge(context: *mut c_void, _: u64, _: u64, _: u64) -> abi::Status {
        unsafe { &mut *context.cast::<Mock>() }.acknowledged += 1;
        abi::OK
    }

    unsafe extern "C" fn invalidate(_: *mut c_void, _: u64, _: u64) {}

    #[test]
    fn async_replacement_preserves_dialogue_pauses_and_skip_releases_the_request() {
        let mut mock = Mock::default();
        let services = Arc::new(ServiceContext {
            session: 1,
            epoch: AtomicU64::new(1),
            cancelled: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            text: None,
            window: None,
            host_cancel: None,
        });
        let mut bridge = Translation::new(
            services.clone(),
            abi::AsyncTextServiceV1 {
                version: 1,
                size: std::mem::size_of::<abi::AsyncTextServiceV1>() as u32,
                context: std::ptr::addr_of_mut!(mock).cast(),
                submit: Some(submit),
                poll: Some(poll),
                acknowledge: Some(acknowledge),
                cancel: Some(cancel),
                invalidate: Some(invalidate),
            },
        );
        let line = || {
            let packet = Packet::from_history([0; 3], None, b"first<1>$second".to_vec());
            (
                packet.reveal(encoding_rs::SHIFT_JIS, 0, 30, true).unwrap(),
                "Traveler".into(),
            )
        };
        assert!(bridge.submit(line()).is_none());
        assert_eq!(
            mock.submitted,
            [
                (abi::TEXT_DIALOGUE, "first".into()),
                (abi::TEXT_DIALOGUE, "second".into()),
                (abi::TEXT_SPEAKER, "Traveler".into()),
            ]
        );
        assert!(bridge.poll(false).is_none());
        mock.ready = true;
        let (mut reveal, speaker) = bridge.poll(false).unwrap();
        assert_eq!(speaker, "旅人");
        assert_eq!(mock.acknowledged, 1);
        reveal.start_at(300);
        assert_eq!(reveal.tick(299, false, false, false), None);
        assert_eq!(reveal.tick(300, false, false, false), Some("新しい文"));
        assert_eq!(reveal.tick(900, false, false, false), None);
        assert_eq!(reveal.tick(901, true, false, false), None);
        assert_eq!(
            reveal.tick(902, false, false, false),
            Some("新しい文第二句。")
        );

        assert!(bridge.submit(line()).is_none());
        let (reveal, speaker) = bridge.poll(true).unwrap();
        assert_eq!(reveal.segments().collect::<Vec<_>>(), ["first", "second"]);
        assert_eq!(speaker, "Traveler");
        assert_eq!(mock.cancelled, 1);

        assert!(bridge.submit(line()).is_none());
        services.invalidate();
        assert_eq!(bridge.poll(false).unwrap().1, "Traveler");
        assert_eq!(mock.acknowledged, 1);
        assert_eq!(mock.cancelled, 2);
    }
}
