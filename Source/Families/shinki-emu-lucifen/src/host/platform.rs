use shinki_emu_abi as abi;
use shinki_emu_sdk::{
    native::{self, ServiceContext},
    runtime::WindowCommand,
};
use std::{
    io,
    sync::{Arc, atomic::Ordering},
};

pub(super) struct Window {
    services: Arc<ServiceContext>,
    sequence: u64,
}

impl Window {
    pub(super) fn new(services: Arc<ServiceContext>) -> Self {
        Self {
            services,
            sequence: 0,
        }
    }

    fn next_request(&mut self) -> u64 {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        self.sequence
    }

    pub(super) fn control(&mut self, command: WindowCommand) -> bool {
        let request_id = self.next_request();
        native::window_request(&self.services, request_id, &command).is_ok()
    }

    pub(super) fn modal(
        &mut self,
        caption: &str,
        text: &str,
        labels: &[&str],
        initial_text: Option<&str>,
    ) -> io::Result<Option<(usize, String)>> {
        let Some(service) = self.services.window else {
            return Ok(None);
        };
        let Some(call) = service.request else {
            return Ok(None);
        };
        if self.services.is_cancelled() {
            return Ok(None);
        }
        let buttons = labels
            .iter()
            .enumerate()
            .map(|(i, label)| abi::WindowButton {
                id: i as u32 + 1,
                reserved: 0,
                label: abi::Bytes::new(label.as_bytes()),
            })
            .collect::<Vec<_>>();
        let epoch = self.services.epoch.load(Ordering::Acquire);
        let request = abi::WindowRequest {
            session_epoch: self.services.session,
            context_epoch: epoch,
            request_id: self.next_request(),
            kind: abi::WINDOW_MODAL,
            flags: if initial_text.is_some() {
                abi::MODAL_TEXT_INPUT
            } else {
                0
            },
            text: abi::Bytes::new(text.as_bytes()),
            pixels: abi::Bytes::EMPTY,
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            autohide_ms: 0,
            buttons: buttons.as_ptr(),
            button_count: buttons.len(),
            caption: abi::Bytes::new(caption.as_bytes()),
            initial_text: abi::Bytes::new(initial_text.unwrap_or("").as_bytes()),
        };
        let mut buffer = vec![
            0;
            if initial_text.is_some() {
                abi::MAX_MODAL_TEXT
            } else {
                0
            }
        ];
        let mut result = abi::WindowResult {
            selected_button: 0,
            reserved: 0,
            valid_fields: 0,
            fullscreen: 0,
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            input: abi::TextBuffer {
                data: if buffer.is_empty() {
                    std::ptr::null_mut()
                } else {
                    buffer.as_mut_ptr()
                },
                capacity: buffer.len(),
                len: 0,
            },
            visible: 0,
            minimized: 0,
        };
        let mut error = abi::Error::default();
        self.services.waiting.store(true, Ordering::Release);
        // The service is synchronous. All argument storage stays live until it returns.
        let status = unsafe { call(service.context, &request, &mut result, &mut error) };
        self.services.waiting.store(false, Ordering::Release);
        if status == abi::CANCELLED
            || status == abi::UNSUPPORTED
            || self.services.epoch.load(Ordering::Acquire) != epoch
            || self.services.is_cancelled()
        {
            return Ok(None);
        }
        if status != abi::OK || result.valid_fields & abi::WINDOW_RESULT_MODAL == 0 {
            return Err(io::Error::other(
                "Lucifen window service could not show the dialog",
            ));
        }
        let selected = result
            .selected_button
            .checked_sub(1)
            .filter(|&i| (i as usize) < labels.len())
            .ok_or_else(|| io::Error::other("Lucifen window service returned an unknown button"))?;
        let input = buffer
            .get(..result.input.len)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .ok_or_else(|| io::Error::other("Lucifen window service returned invalid UTF-8"))?;
        Ok(Some((selected as usize, input.to_owned())))
    }
}
