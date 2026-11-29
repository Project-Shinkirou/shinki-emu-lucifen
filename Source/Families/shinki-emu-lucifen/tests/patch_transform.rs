use shinki_emu_abi as abi;
use shinki_emu_lucifen::lucifen_query;
use std::{ffi::c_void, ptr};

const REPLACEMENT: &[u8] =
    r#"{"image_offset":12,"encoding":"cp932","expected":"あい","replacement":"うえ"}"#.as_bytes();

fn sob(text: &[u8; 4]) -> Vec<u8> {
    let mut input = b"SOB0".to_vec();
    for word in [
        32u32, // relocation table size
        0, 0, 0, 0, // no engine, native, user, or library relocations
        1, 4, 12, // relocate the operand at code offset 4 to image offset 12
        0, // end of relocation table
        12, 22, // code and image sizes
        8, 0, 0, // push the relocated address, then yield
    ] {
        input.extend_from_slice(&word.to_le_bytes());
    }
    input.extend_from_slice(text);
    input.extend_from_slice(b"\0keep\0");
    input
}

#[derive(Default)]
struct Sink {
    output: Vec<u8>,
    calls: usize,
    reject: Option<abi::Status>,
}

unsafe extern "C" fn write(context: *mut c_void, bytes: abi::Bytes) -> abi::Status {
    let sink = unsafe { &mut *context.cast::<Sink>() };
    sink.calls += 1;
    if let Some(status) = sink.reject {
        return status;
    }
    match unsafe { bytes.as_slice(usize::MAX) } {
        Ok(bytes) => {
            sink.output.extend_from_slice(bytes);
            abi::OK
        }
        Err(status) => status,
    }
}

fn transform(input: &[u8], parameters: &[u8], sink: &mut Sink) -> abi::Status {
    let mut core = ptr::null();
    assert_eq!(unsafe { lucifen_query(abi::ABI_VERSION, &mut core) }, abi::OK);
    let extension = unsafe { &*core }.extension.unwrap();
    let mut table = ptr::null();
    assert_eq!(
        unsafe {
            extension(
                abi::Bytes::from_static(abi::PATCH_TRANSFORM_EXTENSION),
                abi::PATCH_TRANSFORM_VERSION,
                &mut table,
            )
        },
        abi::OK
    );
    let transform = unsafe { &*table.cast::<abi::PatchTransformV1>() }
        .transform
        .unwrap();
    unsafe {
        transform(
            abi::Bytes::from_static(b"sob.replace-text"),
            abi::Bytes::new(input),
            abi::Bytes::new(parameters),
            ptr::from_mut(sink).cast(),
            Some(write),
            ptr::null_mut(),
        )
    }
}

#[test]
fn replaces_only_the_encoded_sob_text_without_a_session() {
    let input = sob(b"\x82\xa0\x82\xa2");
    let mut sink = Sink::default();
    assert_eq!(transform(&input, REPLACEMENT, &mut sink), abi::OK);
    assert_eq!(sink.output, sob(b"\x82\xa4\x82\xa6"));
}

#[test]
fn rejects_a_stale_or_longer_edit_before_emitting_output() {
    let input = sob(b"\x82\xa0\x82\xa2");
    for parameters in [
        r#"{"image_offset":12,"encoding":"cp932","expected":"あう","replacement":"うえ"}"#,
        r#"{"image_offset":12,"encoding":"cp932","expected":"あい","replacement":"うえお"}"#,
    ] {
        let mut sink = Sink::default();
        assert_eq!(
            transform(&input, parameters.as_bytes(), &mut sink),
            abi::INVALID_ARGUMENT
        );
        assert_eq!(sink.calls, 0);
    }
}

#[test]
fn stops_and_returns_the_sink_status() {
    let input = sob(b"\x82\xa0\x82\xa2");
    let mut sink = Sink {
        reject: Some(abi::CAPACITY),
        ..Sink::default()
    };
    assert_eq!(transform(&input, REPLACEMENT, &mut sink), abi::CAPACITY);
    assert_eq!(sink.calls, 1);
}
