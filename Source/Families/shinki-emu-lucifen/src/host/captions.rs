//! Publish only the already revealed prefix. The script packet and slot data
//! stay owned by the engine, including when the host cannot translate.
use shinki_emu_abi as abi;
use shinki_emu_sdk::native::ServiceContext;
use std::sync::{Arc, atomic::Ordering};

pub(crate) struct Captions {
    services: Arc<ServiceContext>,
    sink: abi::CaptionV1,
    sequence: u64,
    id: u64,
    handle: i32,
    speaker: String,
    history: bool,
}
// The host guarantees the callback context until its joined session closes.
unsafe impl Send for Captions {}
impl Captions {
    pub(crate) fn new(services: Arc<ServiceContext>, sink: abi::CaptionV1) -> Self {
        Self {
            services,
            sink,
            sequence: 0,
            id: 0,
            handle: -1,
            speaker: String::new(),
            history: false,
        }
    }
    pub(super) fn begin(&mut self, handle: i32, speaker: &str, history: bool) {
        self.handle = handle;
        self.id += 1;
        self.speaker = speaker.to_owned();
        self.history = history;
    }
    pub(super) fn clear(&mut self) {
        self.visible(self.handle, "", 3);
        self.handle = -1;
    }
    pub(super) fn visible(&mut self, handle: i32, text: &str, state: i32) {
        if self.handle != handle || self.services.is_cancelled() {
            return;
        }
        let emit = if matches!(state, 2 | 3) {
            self.sink.publish
        } else {
            self.sink.preview
        };
        let Some(emit) = emit else { return };
        self.sequence += 1;
        let bytes = if text.is_empty() || state == 4 || text.len() > 65536 {
            br#"{"lines":[]}"#.to_vec()
        } else {
            let line = serde_json::json!({"id":self.id.to_string(),"text":text,
                "speaker":(!self.speaker.is_empty()).then_some(&self.speaker)});
            serde_json::to_vec(&serde_json::json!({"history":self.history,"lines":[line]}))
                .unwrap_or_default()
        };
        if bytes.len() > 65536 {
            return;
        }
        unsafe {
            emit(
                self.sink.context,
                self.services.session,
                self.services.epoch.load(Ordering::Acquire),
                self.sequence,
                abi::Bytes::new(&bytes),
                abi::Bytes::EMPTY,
            );
        }
    }
}
