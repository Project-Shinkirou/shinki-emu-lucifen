use super::*;
use std::path::Path;
use std::{mem::MaybeUninit, ptr};

unsafe extern "C" fn ignore_log(_: *mut c_void, _: *const abi::LogRecord) {}
unsafe extern "C" fn flush_logs(_: *mut c_void) {}
unsafe extern "C" fn not_cancelled(_: *mut c_void, _: u64) -> u32 {
    0
}

// Small LPK1 with an uncompressed record per member, and no shared prefix.
fn script_archive(members: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut trie = vec![members.len() as u8];
    trie.resize(1 + members.len() * 3, 0);
    for (record, (name, _)) in members.iter().enumerate() {
        let edge = 1 + record * 3;
        trie[edge] = name[0];
        let relative = (trie.len() - edge - 3) as u16;
        trie[edge + 1..edge + 3].copy_from_slice(&relative.to_le_bytes());
        for letter in &name[1..] {
            trie.extend([1, *letter, 0, 0]);
        }
        trie.extend([1, 0, record as u8, 0]);
    }
    let mut index = Vec::new();
    index.extend((members.len() as u32).to_le_bytes());
    index.extend([0, 0]); // No shared prefix; trie uses 16-bit offsets.
    index.extend((trie.len() as u32).to_le_bytes());
    index.extend(trie);
    let mut offset = (8 + index.len() + members.len() * 8) as u32;
    for (_, data) in members {
        let size = data.len() as u32;
        index.extend(offset.to_le_bytes());
        index.extend(size.to_le_bytes());
        offset += size;
    }
    let index_key = b"SCRIPT".iter().fold(0x9a63_9de5u32, |key, &b| {
        (key ^ u32::from(b)).rotate_left(7)
    });
    let mut archive = b"LPK1".to_vec();
    archive.extend((index_key ^ (2 << 24 | index.len() as u32)).to_le_bytes());
    let (mut key, mut rotate) = (index_key, 0x3174_6285u32);
    for word in index.chunks_exact_mut(4) {
        for (byte, mask) in word.iter_mut().zip(key.to_le_bytes()) {
            *byte ^= mask;
        }
        rotate = rotate.rotate_left(4);
        key = key.rotate_right(rotate & 31);
    }
    archive.extend(index);
    for (_, data) in members {
        archive.extend_from_slice(data);
    }
    archive
}

fn game(root: &Path) {
    let relocations = [
        0u32, // EngineVariable count
        3, 4, 589, 20, 237, 36, 247, // NativeFunction relocations
        0, 0, // UserVariable and LibraryOffset counts
        3, 8, 52, 28, 52, 40, 52, // ImageOffset relocations
        0,  // End of relocation table
    ];
    let mut main = b"SOB0".to_vec();
    let code = [
        5u32, 0, 0, 0, // Open the selected audio device (589).
        5, 0, 0, 0, // Read the display ID (237) into the fill block at 52.
        5, 0, 0, 0, // Fill the display (247).
        1, // Return.
    ];
    let args = [0, 64, 128, 192]; // Initially the 0 selector for audio open.
    let code_len = code.len() as u32 * 4;
    for word in [4 * relocations.len() as u32]
        .into_iter()
        .chain(relocations)
        .chain([code_len, code_len + args.len() as u32 * 4])
        .chain(code)
        .chain(args)
    {
        main.extend(word.to_le_bytes());
    }
    let mut system = [0; 24];
    system[..6].copy_from_slice(&[22, 0, 2, 0, 1, 0]); // LL_APP.SYS: 2×1 display
    system[23] = 1; // Native SAVEDATA mode.
    let script = script_archive(&[
        (b"gameinit.sob", &main),
        (b"ll_app.sys", &system),
        (b"main.sob", &main),
    ]);
    std::fs::write(root.join("ScRiPt.LpK"), script).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn browser_reads_lpk_members_through_the_optional_abi() {
    use shinki_emu_sdk::vfs::{Browser, Format};

    let root = tempfile::tempdir().unwrap();
    game(root.path());
    let table = unsafe { API.table::<abi::VfsV1>(abi::VFS_EXTENSION, abi::VfsV1::HEADER) }
        .unwrap()
        .unwrap();
    let browser = unsafe { Browser::open(table, root.path()) }.unwrap();
    let entries = browser.entries().unwrap();
    for path in [
        "logical/script/gameinit.sob",
        "archive/script.lpk/gameinit.sob",
    ] {
        let entry = entries.iter().find(|entry| entry.path == path).unwrap();
        let mut head = [0; 4];
        let len = browser.read(entry.id, Format::Raw, 0, &mut head).unwrap();
        assert_eq!(len, 4);
        assert_eq!(&head, b"SOB0");
        assert_eq!(
            browser
                .read(entry.id, Format::Raw, entry.size, &mut head)
                .unwrap(),
            0
        );
    }
}

#[test]
fn explicit_null_audio_session_delivers_cpu_frame_with_independent_lease() {
    let mut api = ptr::null();
    assert_eq!(
        unsafe { lucifen_query(abi::ABI_VERSION, &mut api) },
        abi::OK
    );
    let api = unsafe { &*api };
    api.validate().unwrap();
    let init = unsafe {
        api.table::<abi::DiagnosticsSinkV1>(
            abi::DIAGNOSTICS_EXTENSION,
            abi::DiagnosticsSinkV1::HEADER,
        )
    }
    .unwrap()
    .unwrap()
    .initialize
    .unwrap();
    let acquire =
        unsafe { api.table::<abi::CpuFrameV1>(abi::CPU_FRAME_EXTENSION, abi::CpuFrameV1::HEADER) }
            .unwrap()
            .unwrap()
            .frame
            .unwrap();
    assert!(
        unsafe { api.table::<abi::ProbeV1>(abi::PROBE_EXTENSION, abi::ProbeV1::HEADER) }
            .unwrap()
            .is_none()
    );
    let mut error = abi::Error::default();
    let diagnostics = abi::Diagnostics {
        header: abi::Header::of::<abi::Diagnostics>(),
        context: ptr::null_mut(),
        emit: Some(ignore_log),
        flush: Some(flush_logs),
    };
    assert_eq!(unsafe { init(&diagnostics, &mut error) }, abi::OK);
    let root = tempfile::tempdir().unwrap();
    game(root.path());
    let path = root.path().to_str().unwrap();
    let config = abi::ConfigEntry {
        id: abi::Bytes::from_static(HEADLESS_AUDIO_DEVICE.as_bytes()),
        value: abi::ConfigValue {
            kind: abi::VALUE_ENUM,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: abi::Bytes::from_static(NULL_AUDIO_DEVICE.as_bytes()),
        },
    };
    unsafe extern "C" fn reply(
        ctx: *mut c_void,
        msg: *const abi::CallbackMessageV1,
    ) -> abi::Status {
        let msg = unsafe { &*msg };
        if msg.kind != abi::CALLBACK_RETURN
            || msg.id != 8
            || msg.parent != 5
            || msg.status != abi::OK
        {
            return abi::INVALID_ARGUMENT;
        }
        let payload = unsafe { msg.payload.text(5) }.unwrap_or_default();
        if !matches!(payload, "true" | "false") {
            return abi::INVALID_ARGUMENT;
        }
        unsafe { *ctx.cast::<bool>() = true };
        abi::OK
    }
    let mut replied = false;
    let sink = abi::CallbackV1 {
        header: abi::CallbackV1::HEADER,
        context: ptr::from_mut(&mut replied).cast(),
        count: 0,
        methods: ptr::null(),
        callback: Some(reply),
    };
    let service = abi::ServiceEntry::new(abi::CALLBACK_EXTENSION, 1, &sink);
    let mut request = abi::OpenRequest {
        header: abi::Header::of::<abi::OpenRequest>(),
        game_path: abi::Bytes::new(path.as_bytes()),
        session_epoch: 37,
        configuration: ptr::null(),
        configuration_count: 0,
        window: abi::WindowState {
            drawable_width: 2,
            drawable_height: 1,
            scale_factor: 1.0,
            focused: 1,
            suspended: 0,
        },
        host: abi::HostServices {
            header: abi::Header::of::<abi::HostServices>(),
            text: abi::TextService {
                context: ptr::null_mut(),
                request: None,
                acknowledge: None,
                invalidate: None,
            },
            window: abi::WindowService {
                context: ptr::null_mut(),
                request: None,
                invalidate: None,
            },
            cancellation: abi::CancellationService {
                context: ptr::null_mut(),
                is_cancelled: Some(not_cancelled),
            },
        },
        module_owner: ptr::null_mut(),
        render_extent: abi::Extent::default(),
        services: &service,
        service_count: 1,
    };
    let mut output = MaybeUninit::<abi::OpenResult>::uninit();
    #[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
    {
        let status = unsafe { api.open.unwrap()(&request, output.as_mut_ptr(), &mut error) };
        assert_eq!(status, abi::INVALID_STATE);
        assert_eq!(
            &error.code[..error.code_len as usize],
            b"SHINKI_EMU_ANDROID_AUDIO_CONTEXT"
        );
        assert!(unsafe { ptr::addr_of!((*output.as_ptr()).session).read() }.is_null());
    }
    request.configuration = &config;
    request.configuration_count = 1;
    let status = unsafe { api.open.unwrap()(&request, output.as_mut_ptr(), &mut error) };
    assert_eq!(
        status,
        abi::OK,
        "{}",
        String::from_utf8_lossy(&error.message[..error.message_len as usize])
    );
    let output = unsafe { output.assume_init() };
    let route =
        unsafe { api.table::<abi::CallbackV1>(abi::CALLBACK_EXTENSION, abi::CallbackV1::HEADER) }
            .unwrap()
            .unwrap();
    unsafe { route.validate().unwrap() };
    let dispatch = route.callback.unwrap();
    let mut msg = abi::CallbackMessageV1 {
        session_epoch: request.session_epoch,
        context_epoch: output.context_epoch,
        id: 8,
        parent: 5,
        kind: abi::CALLBACK_CALL,
        method: 0,
        status: 0,
        reserved: 0,
        payload: abi::Bytes::from_static(b"null"),
    };
    let mut session_state = abi::SessionState {
        state: 0,
        flags: 0,
        context_epoch: 0,
        output_epoch: 0,
        error: abi::Error::default(),
    };
    let status = loop {
        assert_eq!(
            unsafe { api.state.unwrap()(output.session, &mut session_state, &mut error) },
            abi::OK
        );
        msg.context_epoch = session_state.context_epoch;
        let status = unsafe { dispatch(output.session, &msg) };
        if status != abi::STALE_CONTEXT {
            break status;
        }
    };
    assert_eq!(status, abi::OK);
    assert!(replied);
    replied = false;
    msg.method = 1;
    assert_eq!(
        unsafe { dispatch(output.session, &msg) },
        abi::INVALID_STATE
    );
    assert!(!replied);
    msg.context_epoch += 1;
    assert_eq!(
        unsafe { dispatch(output.session, &msg) },
        abi::STALE_CONTEXT
    );
    let frame = |after| {
        let mut result = MaybeUninit::<abi::FrameSurface>::uninit();
        assert_eq!(
            unsafe { acquire(output.session, after, result.as_mut_ptr(), ptr::null_mut()) },
            abi::OK
        );
        let frame = unsafe { result.assume_init() };
        frame.validate_cpu(request.session_epoch).unwrap();
        assert_eq!(frame.identity.output_epoch, output.output_epoch);
        frame
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let first = loop {
        let frame = frame(abi::FrameIdentity::default());
        if frame.state == abi::FRAME_READY {
            break frame;
        }
        assert_eq!(frame.state, abi::FRAME_PENDING);
        assert!(
            Instant::now() < deadline,
            "Lucifen did not present its smoke-test frame"
        );
        thread::sleep(Duration::from_millis(1));
    };
    let unchanged = frame(first.identity);
    assert_eq!(unchanged.state, abi::FRAME_UNCHANGED);
    let additional = [
        frame(abi::FrameIdentity::default()),
        frame(abi::FrameIdentity::default()),
    ];
    assert!(
        additional
            .iter()
            .all(|frame| frame.state == abi::FRAME_READY)
    );
    let exhausted = frame(abi::FrameIdentity::default());
    assert_eq!(exhausted.state, abi::FRAME_PENDING);
    assert_eq!(exhausted.identity, first.identity);
    for frame in additional {
        unsafe { frame.cpu.release.unwrap()(frame.cpu.owner) };
    }
    assert_eq!(
        unsafe { api.close.unwrap()(output.session, &mut error) },
        abi::OK
    );
    let pixels = unsafe { first.cpu.pixels.as_slice(8) }.unwrap();
    assert_eq!(pixels, &[64, 128, 192, 255, 64, 128, 192, 255]);
    unsafe { first.cpu.release.unwrap()(first.cpu.owner) };
}

#[test]
fn android_context_negotiation_requires_the_matching_abi_and_valid_handles() {
    let mut table = ptr::dangling::<c_void>();
    let name = abi::Bytes::from_static(abi::ANDROID_CONTEXT_EXTENSION);
    let version = abi::ANDROID_CONTEXT_VERSION;
    assert_eq!(
        unsafe { extension(name, version + 1, &mut table) },
        abi::UNSUPPORTED
    );
    assert!(table.is_null());
    let status = unsafe { extension(name, version, &mut table) };
    #[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
    {
        assert_eq!(status, abi::OK);
        assert!(!table.is_null());
        let table = unsafe { &*table.cast::<abi::AndroidContextV1>() };
        assert!(table.header.accepts::<abi::AndroidContextV1>());
        let mut error = abi::Error::default();
        assert_eq!(
            unsafe { table.initialize.unwrap()(ptr::null_mut(), ptr::null_mut(), &mut error) },
            abi::INVALID_ARGUMENT
        );
    }
    #[cfg(not(all(target_os = "android", feature = "dynamic-plugin-export")))]
    {
        assert_eq!(status, abi::UNSUPPORTED);
        assert!(table.is_null());
    }
}

#[test]
fn declares_asset_upscale_and_independent_output_capabilities() {
    let descriptor = descriptor();
    for key in [
        abi::ASSET_UPSCALE_SERVICE,
        abi::GPU_SCENE_SERVICE,
        b"shinki.emu.caption_output",
        abi::CAP_TEXT_HOOK,
    ] {
        // SAFETY: the descriptor and its behavior callback are owned by this module.
        assert!(unsafe { descriptor.supports(key, 1) }.unwrap());
        assert_eq!(unsafe { descriptor.supports(key, 2) }, Err(abi::INCOMPATIBLE));
    }
}
