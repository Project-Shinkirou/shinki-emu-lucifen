use crate::dialogue::MessageReveal;
use shinki_emu_abi as abi;
use shinki_emu_sdk::{
    native::ServiceContext,
    runtime::{MAX_SYMBOL_BYTES, MAX_TEXT_BYTES},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

const MAX_ITEMS: usize = 128;
const MAX_BATCH_BYTES: usize = 1024 * 1024;
const WAIT_LIMIT: Duration = Duration::from_secs(30);

pub(crate) struct Translation {
    services: Arc<ServiceContext>,
    sink: abi::AsyncTextServiceV1,
    request_id: u64,
    pending: Option<Pending>,
}

// The host callbacks are thread-safe and live until the native worker is joined.
unsafe impl Send for Translation {}

type Line = (MessageReveal, String);

struct Pending {
    line: Line,
    epoch: u64,
    started: Instant,
    indices: Vec<Option<usize>>,
    bytes: Vec<u8>,
    ranges: Vec<abi::TextRange>,
}

impl Translation {
    pub(crate) fn new(services: Arc<ServiceContext>, sink: abi::AsyncTextServiceV1) -> Self {
        Self {
            services,
            sink,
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
            items.push(abi::TextItem {
                id: items.len() as u64 + 1,
                kind,
                reserved: 0,
                text: abi::Bytes::new(text.as_bytes()),
            });
        }
        let total = items.iter().map(|item| item.text.len).sum::<usize>();
        if total == 0 || total > MAX_BATCH_BYTES || self.services.is_cancelled() {
            return Some(line);
        }
        let Some(request_id) = self.request_id.checked_add(1) else {
            return Some(line);
        };
        self.request_id = request_id;
        let epoch = self.services.epoch.load(Ordering::Acquire);
        let request = abi::TextRequest {
            session_epoch: self.services.session,
            context_epoch: epoch,
            request_id,
            items: items.as_ptr(),
            item_count: items.len(),
        };
        let mut diagnostic = abi::Error::default();
        if unsafe { self.sink.submit.unwrap()(self.sink.context, &request, &mut diagnostic) }
            != abi::OK
        {
            return Some(line);
        }
        let item_count = items.len();
        self.pending = Some(Pending {
            line,
            epoch,
            started: Instant::now(),
            indices,
            bytes: vec![0; total.max(1024)],
            ranges: vec![
                abi::TextRange {
                    id: 0,
                    offset: 0,
                    len: 0
                };
                item_count
            ],
        });
        None
    }

    pub(super) fn poll(&mut self, skip: bool) -> Option<Line> {
        let mut pending = self.pending.take()?;
        if !skip && pending.started.elapsed() < WAIT_LIMIT && self.current(pending.epoch) {
            let mut diagnostic = abi::Error::default();
            let mut resized = false;
            loop {
                let mut result = abi::TextResult {
                    bytes: pending.bytes.as_mut_ptr(),
                    byte_capacity: pending.bytes.len(),
                    byte_count: 0,
                    items: pending.ranges.as_mut_ptr(),
                    item_capacity: pending.ranges.len(),
                    item_count: 0,
                };
                let status = unsafe {
                    self.sink.poll.unwrap()(
                        self.sink.context,
                        self.services.session,
                        pending.epoch,
                        self.request_id,
                        &mut result,
                        &mut diagnostic,
                    )
                };
                match status {
                    abi::PENDING => {
                        self.pending = Some(pending);
                        return None;
                    }
                    abi::CAPACITY
                        if !resized
                            && result.item_count == pending.ranges.len()
                            && result.byte_count > pending.bytes.len()
                            && result.byte_count <= MAX_BATCH_BYTES =>
                    {
                        pending.bytes.resize(result.byte_count, 0);
                        resized = true;
                    }
                    abi::OK => {
                        let replacement = pending.replacements(&result);
                        let acknowledged = unsafe {
                            self.sink.acknowledge.unwrap()(
                                self.sink.context,
                                self.services.session,
                                pending.epoch,
                                self.request_id,
                            )
                        };
                        if acknowledged != abi::OK {
                            break;
                        }
                        if self.current(pending.epoch)
                            && let Some((segments, speaker)) = replacement
                        {
                            pending.line.0.replace_segments(&segments);
                            if let Some(speaker) = speaker {
                                pending.line.1 = speaker;
                            }
                        }
                        return Some(pending.line);
                    }
                    _ => break,
                }
            }
        }
        self.cancel(pending.epoch);
        Some(pending.line)
    }

    fn current(&self, epoch: u64) -> bool {
        !self.services.is_cancelled() && self.services.epoch.load(Ordering::Acquire) == epoch
    }

    fn cancel(&self, epoch: u64) {
        unsafe {
            self.sink.cancel.unwrap()(
                self.sink.context,
                self.services.session,
                epoch,
                self.request_id,
            );
        }
    }
}

impl Drop for Translation {
    fn drop(&mut self) {
        if let Some(pending) = &self.pending {
            self.cancel(pending.epoch);
        }
    }
}

impl Pending {
    fn replacements(
        &self,
        result: &abi::TextResult,
    ) -> Option<(Vec<Option<String>>, Option<String>)> {
        let (&speaker, segments) = self.indices.split_last()?;
        let bytes = self.bytes.get(..result.byte_count)?;
        if result.item_count != self.ranges.len() {
            return None;
        }
        let read = |index: usize, kind| {
            let range = self.ranges.get(index)?;
            if range.id != index as u64 + 1 || range.len > item_limit(kind) {
                return None;
            }
            let end = range.offset.checked_add(range.len)?;
            let text = std::str::from_utf8(bytes.get(range.offset..end)?).ok()?;
            (!text.contains('\0')).then_some(text)
        };
        let mut translated = Vec::with_capacity(segments.len());
        for index in segments {
            translated.push(match index {
                Some(index) => Some(read(*index, abi::TEXT_DIALOGUE)?.to_owned()),
                None => None,
            });
        }
        let speaker = match speaker {
            Some(index) => Some(read(index, abi::TEXT_SPEAKER)?.to_owned()),
            None => None,
        };
        Some((translated, speaker))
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
