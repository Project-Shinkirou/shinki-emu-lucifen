use crate::{Host, Step, Surface, graphics::OutputRequest, host::StoryAction, sound::AudioControl};
use serde::Deserialize;
use shinki_emu_abi as abi;
use shinki_emu_lucifen_formats::{FORMAT_ID, Sob};
use shinki_emu_sdk::{
    StageCanvas,
    native::{self, NativeFailure, ServiceContext},
    runtime::{ConfigValue, RuntimeEvent},
};
use std::{
    borrow::Cow,
    ffi::c_void,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const PLUGIN_ID: &str = "shinki.emu.lucifen";
const FORMATS: &[abi::Bytes] = &[abi::Bytes::from_static(FORMAT_ID.as_bytes())];
const TEXT_ENCODING: &str = "text_encoding";
const MEDIA_ROOT: &str = "media_root";
const DEFAULT_HARDWARE_COMPOSITING: bool = true;
const SKIP_LAUNCHER_VALIDATION: &str = "skip_launcher_validation";
const SKIP_LEGACY_SYSTEM_UI: &str = "skip_legacy_system_ui";
const HARDWARE_COMPOSITING: &str = "hardware_compositing";
#[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
const HEADLESS_AUDIO_DEVICE: &str = "headless_audio_device";
#[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
const NULL_AUDIO_DEVICE: &str = "nullaudiodevice";
#[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
const AUDIO_DEVICES: &[abi::Bytes] = &[
    abi::Bytes::from_static(b"native"),
    abi::Bytes::from_static(NULL_AUDIO_DEVICE.as_bytes()),
];
#[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
const AUDIO_DEVICE_LABELS: &[abi::Bytes] = &[
    abi::Bytes::from_static(b"Native audio"),
    abi::Bytes::from_static(b"Clocked null audio (test only)"),
];
macro_rules! capabilities {
    ($($extra:expr => $version:expr),*) => {
        abi::behaviors!(
            abi::CAP_CPU_SURFACE => 1,
            abi::CAP_NATIVE_EMBEDDED_TEXT => 1,
            abi::CAP_RENDER_EXTENT => 1,
            b"shinki.emu.caption_output" => 1,
            abi::CAP_TEXT_HOOK => 1,
            abi::CAP_ASYNC_TEXT => 1,
            $($extra => $version,)*
        )
    };
}

#[cfg(not(target_arch = "wasm32"))]
const CAPABILITIES: abi::BehaviorQuery = capabilities!(
    abi::GPU_SCENE_SERVICE => 1,
    abi::ASSET_UPSCALE_SERVICE => 1
);
#[cfg(target_arch = "wasm32")]
const CAPABILITIES: abi::BehaviorQuery = capabilities!();
const RENDER: abi::RenderExtentSupport = abi::RenderExtentSupport {
    min: abi::Extent {
        width: 64,
        height: 64,
    },
    max: abi::Extent {
        width: 4096,
        height: 4096,
    },
    default: abi::Extent {
        width: 0,
        height: 0,
    },
    flags: abi::RENDER_PRESERVE_ASPECT,
    reserved: 0,
};
static INITIALIZED: AtomicBool = AtomicBool::new(false);

const CAPTION_OVERLAY: &str = "caption_overlay";
const CONFIGURATION: &[abi::ConfigField] = &[
    abi::ConfigField {
        id:abi::Bytes::from_static(CAPTION_OVERLAY.as_bytes()),
        label:abi::Bytes::from_static(b"External dialogue captions"),
        group:abi::Bytes::from_static(b"Translation"),
        description:abi::Bytes::from_static(b"Keep the original dialogue in the game. Send visible text to Manager for caption translation."),
        default_value:abi::ConfigValue{kind:abi::VALUE_BOOL,reserved:0,integer:0,number:0.0,text:abi::Bytes::EMPTY},
        integer_min:0,integer_max:0,number_min:0.,number_max:0.,max_bytes:0,flags:0,
        choices:std::ptr::null(),choice_count:0,choice_labels:std::ptr::null(),step:0.,unit:abi::Bytes::EMPTY,
    },
    abi::ConfigField {
        id: abi::Bytes::from_static(TEXT_ENCODING.as_bytes()),
        label: abi::Bytes::from_static(b"Script text encoding"),
        group: abi::Bytes::from_static(b"Text"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_STRING,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: abi::Bytes::from_static(b"cp932"),
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 16,
        flags: 0,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::from_static(b"cp932 or gbk"),
        choice_labels: std::ptr::null(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
    abi::ConfigField {
        id: abi::Bytes::from_static(MEDIA_ROOT.as_bytes()),
        label: abi::Bytes::from_static(b"Game media directory"),
        group: abi::Bytes::from_static(b"Installation"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_STRING,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: abi::Bytes::EMPTY,
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 4096,
        flags: abi::CONFIG_FLAG_ADVANCED,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::from_static(
            b"Directory at the root of the original game media, if requested by the game.",
        ),
        choice_labels: std::ptr::null(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
    abi::ConfigField {
        id: abi::Bytes::from_static(SKIP_LAUNCHER_VALIDATION.as_bytes()),
        label: abi::Bytes::from_static(b"Skip Windows launcher validation"),
        group: abi::Bytes::from_static(b"Installation"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_BOOL,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: abi::Bytes::EMPTY,
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 0,
        flags: abi::CONFIG_FLAG_ADVANCED,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::from_static(
            b"Use the startup identifier in the original script when the Windows launcher is unavailable.",
        ),
        choice_labels: std::ptr::null(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
    abi::ConfigField {
        id: abi::Bytes::from_static(SKIP_LEGACY_SYSTEM_UI.as_bytes()),
        label: abi::Bytes::from_static(b"Skip legacy system controls"),
        group: abi::Bytes::from_static(b"Installation"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_BOOL,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: abi::Bytes::EMPTY,
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 0,
        flags: abi::CONFIG_FLAG_ADVANCED,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::from_static(
            b"Skip registration and polling of controls supplied by the original launcher.",
        ),
        choice_labels: std::ptr::null(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
    abi::ConfigField {
        id: abi::Bytes::from_static(HARDWARE_COMPOSITING.as_bytes()),
        label: abi::Bytes::from_static(b"Hardware compositing"),
        group: abi::Bytes::from_static(b"Graphics"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_BOOL,
            reserved: 0,
            integer: DEFAULT_HARDWARE_COMPOSITING as i64,
            number: 0.0,
            text: abi::Bytes::EMPTY,
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 0,
        flags: 0,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::from_static(b"Composite normal scenes on the GPU. Native effects retain their original pixel rules."),
        choice_labels: std::ptr::null(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
    #[cfg(not(any(target_env = "ohos", target_arch="wasm32")))]
    abi::ConfigField {
        id: abi::Bytes::from_static(HEADLESS_AUDIO_DEVICE.as_bytes()),
        label: abi::Bytes::from_static(b"Headless audio device"),
        group: abi::Bytes::from_static(b"Diagnostics"),
        default_value: abi::ConfigValue {
            kind: abi::VALUE_ENUM,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: AUDIO_DEVICES[0],
        },
        integer_min: 0,
        integer_max: 0,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: 0,
        flags: abi::CONFIG_FLAG_ADVANCED,
        choices: AUDIO_DEVICES.as_ptr(),
        choice_count: AUDIO_DEVICES.len(),
        description: abi::Bytes::from_static(b"Use a clocked PCM sink for explicit audio tests."),
        choice_labels: AUDIO_DEVICE_LABELS.as_ptr(),
        step: 0.0,
        unit: abi::Bytes::EMPTY,
    },
];

fn descriptor() -> abi::Descriptor {
    abi::Descriptor {
        header: abi::Header::of::<abi::Descriptor>(),
        family_id: abi::Bytes::from_static(b"lucifen"),
        plugin_id: abi::Bytes::from_static(PLUGIN_ID.as_bytes()),
        version: abi::Bytes::from_static(
            option_env!("SHINKI_EMU_PRODUCT_VERSION")
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .as_bytes(),
        ),
        behavior: Some(CAPABILITIES),
        formats: FORMATS.as_ptr(),
        format_count: FORMATS.len(),
        configuration: CONFIGURATION.as_ptr(),
        configuration_count: CONFIGURATION.len(),
        display_name: abi::Bytes::from_static(b"Shinki Lucifen"),
        family_name: abi::Bytes::from_static(b"Lucifen"),
        render: RENDER,
    }
}

static API: abi::CoreApi = abi::CoreApi {
    header: abi::Header::of::<abi::CoreApi>(),
    layout: abi::CORE_LAYOUT,
    describe: Some(describe),
    open: Some(open),
    input: Some(input),
    state: Some(state),
    cancel: Some(cancel),
    close: Some(close),
    #[cfg(not(target_arch = "wasm32"))]
    extension: Some(shinki_emu_sdk::vfs_extension!(
        crate::assets::browser::mount,
        extension,
        crate::assets::browser::mount_tree
    )),
    #[cfg(target_arch = "wasm32")]
    extension: Some(extension),
};

static PATCH_TRANSFORM: abi::PatchTransformV1 = abi::PatchTransformV1 {
    header: abi::PatchTransformV1::HEADER,
    transform: Some(transform),
};

const MENU_SAVE: u32 = abi::CONTROL_CORE_BASE;
const MENU_LOAD: u32 = abi::CONTROL_CORE_BASE + 1;
const MENU_TITLE: u32 = abi::CONTROL_CORE_BASE + 2;
const MENU_QUIT: u32 = abi::CONTROL_CORE_BASE + 3;
static SESSION_MENU_ITEMS: [abi::SessionMenuItem; 4] = [
    abi::SessionMenuItem {
        control: MENU_SAVE,
        icon: abi::MENU_ICON_SAVE,
        label: abi::Bytes::from_static("存档…".as_bytes()),
    },
    abi::SessionMenuItem {
        control: MENU_LOAD,
        icon: abi::MENU_ICON_LOAD,
        label: abi::Bytes::from_static("读档…".as_bytes()),
    },
    abi::SessionMenuItem {
        control: MENU_TITLE,
        icon: abi::MENU_ICON_GENERIC,
        label: abi::Bytes::from_static("返回标题…".as_bytes()),
    },
    abi::SessionMenuItem {
        control: MENU_QUIT,
        icon: abi::MENU_ICON_GENERIC,
        label: abi::Bytes::from_static("退出游戏…".as_bytes()),
    },
];
static SESSION_MENU: abi::SessionMenuApi = abi::SessionMenuApi {
    header: abi::SessionMenuApi::HEADER,
    items: SESSION_MENU_ITEMS.as_ptr(),
    count: SESSION_MENU_ITEMS.len(),
};

#[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
static ANDROID_CONTEXT: abi::AndroidContextV1 = abi::AndroidContextV1 {
    header: abi::Header::of::<abi::AndroidContextV1>(),
    initialize: Some(initialize_android_context),
};

#[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
unsafe extern "C" fn initialize_android_context(
    java_vm: *mut c_void,
    application: *mut c_void,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || unsafe {
        shinki_emu_sdk::android_audio::bind_context(java_vm, application)
    })
}

/// # Safety
/// The output must be null or writable for one pointer.
pub unsafe extern "C" fn lucifen_query(
    version: u32,
    output: *mut *const abi::CoreApi,
) -> abi::Status {
    if output.is_null() {
        return abi::INVALID_ARGUMENT;
    }
    unsafe { output.write(std::ptr::null()) };
    if version != abi::ABI_VERSION {
        return abi::UNSUPPORTED;
    }
    unsafe { output.write(&API) };
    abi::OK
}

/// # Safety
/// The output must be null or writable for one pointer.
#[cfg(feature = "dynamic-plugin-export")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shinki_emu_query(
    version: u32,
    output: *mut *const abi::CoreApi,
) -> abi::Status {
    unsafe { lucifen_query(version, output) }
}

fn failure(status: abi::Status) -> NativeFailure {
    NativeFailure::new(
        status,
        "SHINKI_EMU_LUCIFEN_ABI",
        "Invalid Lucifen host operation",
    )
}

fn runtime_error(error: std::io::Error) -> NativeFailure {
    NativeFailure::new(
        abi::CORE_ERROR,
        "SHINKI_EMU_LUCIFEN_RUNTIME",
        error.to_string(),
    )
}

fn boundary(
    error: *mut abi::Error,
    operation: impl FnOnce() -> Result<(), NativeFailure>,
) -> abi::Status {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)).unwrap_or_else(|_| {
            Err(NativeFailure::new(
                abi::PANICKED,
                "SHINKI_EMU_LUCIFEN_PANIC",
                "Lucifen core panicked",
            ))
        });
    match result {
        Ok(()) => {
            if !error.is_null() {
                unsafe { error.write(abi::Error::default()) };
            }
            abi::OK
        }
        Err(cause) => {
            if !error.is_null() {
                unsafe { error.write(cause.diagnostic()) };
            }
            cause.status
        }
    }
}

fn initialized() -> Result<(), NativeFailure> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(failure(abi::INVALID_STATE))
    }
}

unsafe extern "C" fn initialize(
    diagnostics: *const abi::Diagnostics,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let diagnostics =
            unsafe { diagnostics.as_ref() }.ok_or_else(|| failure(abi::INVALID_ARGUMENT))?;
        if !diagnostics.header.accepts::<abi::Diagnostics>() || diagnostics.emit.is_none() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        unsafe { abi::diagnostic_bridge::install(*diagnostics) }.map_err(failure)?;
        INITIALIZED.store(true, Ordering::Release);
        Ok(())
    })
}

unsafe extern "C" fn describe(output: *mut abi::Descriptor, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        initialized()?;
        if output.is_null() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        unsafe { output.write(descriptor()) };
        Ok(())
    })
}

struct Published {
    pixels: Arc<Surface>,
    generation: u64,
    time_ns: u64,
}

fn surface_info(logical: abi::Extent, raster: abi::Extent) -> abi::SurfaceInfo {
    abi::SurfaceInfo {
        kind: abi::SURFACE_CPU,
        pixel_format: abi::PIXEL_RGBA8,
        color: abi::COLOR_SRGB,
        alpha: abi::ALPHA_IGNORED,
        rows: abi::ROWS_TOP_DOWN,
        logical,
        raster,
        stride: u64::from(raster.width) * 4,
    }
}

struct Shared {
    services: Arc<ServiceContext>,
    audio: AudioControl,
    published: Mutex<Option<Published>>,
    surface: OnceLock<abi::SurfaceInfo>,
    leases: Arc<AtomicUsize>,
    state: Mutex<abi::SessionState>,
    story_actions_available: AtomicU8,
}

impl Shared {
    fn cancel(&self) {
        self.services.cancel();
        self.audio.cancel();
    }
}

enum Command {
    Control(u32),
    Input(Vec<RuntimeEvent>),
    Story(StoryAction),
}

struct Session {
    callbacks: Option<abi::CallbackV1>,
    shared: Arc<Shared>,
    commands: SyncSender<Command>,
    worker: Option<JoinHandle<()>>,
    #[cfg(target_arch = "wasm32")]
    execution: std::cell::RefCell<Option<Execution>>,
    #[cfg(target_arch = "wasm32")]
    output: Option<abi::AudioOutputV1>,
    #[cfg(target_arch = "wasm32")]
    _files: crate::worker_fs::Lease,
}

impl Drop for Session {
    fn drop(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(execution) = self.execution.get_mut().as_mut() {
            let _ = execution.host.save_settings();
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(out) = self.output {
            unsafe { out.cancel.unwrap()(out.context) };
        }
        self.shared.cancel();
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

unsafe fn borrow_session<'a>(session: abi::Session) -> Result<&'a Session, NativeFailure> {
    unsafe { session.cast::<Session>().as_ref() }.ok_or_else(|| failure(abi::INVALID_ARGUMENT))
}

unsafe extern "C" fn open(
    raw_request: *const abi::OpenRequest,
    output: *mut abi::OpenResult,
    error: *mut abi::Error,
) -> abi::Status {
    if !output.is_null() {
        unsafe { (*output).session = std::ptr::null_mut() };
    }
    boundary(error, || {
        initialized()?;
        let request =
            unsafe { raw_request.as_ref() }.ok_or_else(|| failure(abi::INVALID_ARGUMENT))?;
        if output.is_null()
            || !request.header.accepts::<abi::OpenRequest>()
            || !request.host.header.accepts::<abi::HostServices>()
            || request.session_epoch == 0
            || request.host.cancellation.is_cancelled.is_none()
        {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        RENDER
            .validate_request(true, request.render_extent)
            .map_err(failure)?;
        let configuration =
            unsafe { native::config_entries(descriptor(), request) }.map_err(failure)?;
        let callbacks = unsafe { abi::CallbackV1::from_request(request) }.map_err(failure)?;
        let text = unsafe { request.async_text() }.map_err(failure)?;
        let mut encoding = None;
        let mut media = None;
        let mut skip_launcher_validation = false;
        let mut skip_legacy_system_ui = false;
        let mut overlay = false;
        #[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
        let mut null_audio = false;
        let mut hardware = DEFAULT_HARDWARE_COMPOSITING;
        for entry in configuration {
            match (entry.id.as_str(), entry.value) {
                (CAPTION_OVERLAY, ConfigValue::Bool(value)) => overlay = value,
                (TEXT_ENCODING, ConfigValue::String(value)) => encoding = Some(value),
                (MEDIA_ROOT, ConfigValue::String(value)) if !value.is_empty() => {
                    media = Some(PathBuf::from(value));
                }
                (SKIP_LAUNCHER_VALIDATION, ConfigValue::Bool(value)) => {
                    skip_launcher_validation = value;
                }
                (SKIP_LEGACY_SYSTEM_UI, ConfigValue::Bool(value)) => {
                    skip_legacy_system_ui = value;
                }
                (HARDWARE_COMPOSITING, ConfigValue::Bool(value)) => hardware = value,
                #[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
                (HEADLESS_AUDIO_DEVICE, ConfigValue::Enum(device)) => {
                    null_audio = device == NULL_AUDIO_DEVICE;
                }
                _ => {}
            }
        }
        if !matches!(encoding.as_deref(), None | Some("cp932" | "gbk")) {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        #[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
        if !null_audio {
            shinki_emu_sdk::android_audio::require_context()?;
        }
        let audio = AudioControl::default();
        #[cfg(not(any(target_env = "ohos", target_arch = "wasm32")))]
        let audio = {
            let mut audio = audio;
            audio.null_device = null_audio;
            audio
        };
        #[cfg(target_arch = "wasm32")]
        let files = unsafe { crate::worker_fs::Lease::acquire(raw_request) }.map_err(failure)?;
        #[cfg(target_arch = "wasm32")]
        let audio_output =
            unsafe { abi::AudioOutputV1::from_request(raw_request) }.map_err(failure)?;
        let root = PathBuf::from(unsafe { request.game_path.text(32768) }.map_err(failure)?);
        let output_request = OutputRequest {
            extent: request.render_extent,
            #[cfg(not(target_arch = "wasm32"))]
            gpu: hardware
                .then(|| unsafe {
                    shinki_emu_sdk::gpu_scene::GpuSceneHost::from_request(raw_request)
                })
                .transpose()
                .map_err(failure)?
                .flatten()
                .map(Some),
        };
        let shared = Arc::new(Shared {
            services: Arc::new(ServiceContext {
                session: request.session_epoch,
                epoch: AtomicU64::new(1),
                cancelled: AtomicBool::new(false),
                waiting: AtomicBool::new(false),
                text: text.map(|sink| abi::TextService {
                    context: sink.context,
                    request: None,
                    acknowledge: None,
                    invalidate: sink.invalidate,
                }),
                window: request.host.window.request.map(|_| request.host.window),
                host_cancel: Some(request.host.cancellation),
            }),
            audio,
            published: Mutex::default(),
            surface: OnceLock::new(),
            leases: Arc::new(AtomicUsize::new(0)),
            state: Mutex::new(abi::SessionState {
                state: abi::SESSION_RUNNING,
                flags: 0,
                context_epoch: 1,
                output_epoch: 1,
                error: abi::Error::default(),
            }),
            story_actions_available: AtomicU8::new(0),
        });
        #[cfg(not(target_arch = "wasm32"))]
        let (ready, result) = mpsc::sync_channel(1);
        let (commands, receiver) = mpsc::sync_channel(64);
        #[cfg(not(target_arch = "wasm32"))]
        let worker_state = shared.clone();
        let captions = if overlay {
            unsafe { request.service::<abi::CaptionV1>(abi::CAPTION_SERVICE, 2) }
                .map_err(failure)?
                .map(|raw| {
                    crate::host::Captions::new(Arc::clone(&shared.services), unsafe { *raw })
                })
        } else {
            None
        };
        let game = GameRequest {
            captions,
            root,
            encoding,
            media,
            skip_launcher_validation,
            skip_legacy_system_ui,
            output: output_request,
            translation: text
                .filter(|_| !overlay)
                .map(|sink| crate::host::Translation::new(Arc::clone(&shared.services), sink)),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let (session, surface) = {
            let worker = thread::Builder::new()
                .name("lucifen".into())
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run(game, &worker_state, &ready, receiver)
                    }))
                    .unwrap_or_else(|_| Err(failure(abi::PANICKED)));
                    if let Err(cause) = result {
                        let _ = ready.try_send(Err(cause.clone()));
                        if let Ok(mut state) = worker_state.state.lock() {
                            state.state = abi::SESSION_FAILED;
                            state.error = cause.diagnostic();
                        }
                    } else if let Ok(mut state) = worker_state.state.lock() {
                        state.state = abi::SESSION_FINISHED;
                    }
                    worker_state
                        .story_actions_available
                        .store(0, Ordering::Release);
                    worker_state.services.invalidate();
                })
                .map_err(runtime_error)?;
            let session = Box::new(Session {
                callbacks,
                shared,
                commands,
                worker: Some(worker),
            });
            let surface = loop {
                if session.shared.services.is_cancelled() {
                    return Err(failure(abi::CANCELLED));
                }
                match result.recv_timeout(Duration::from_millis(10)) {
                    Ok(info) => break info?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(failure(abi::CORE_ERROR));
                    }
                }
            };
            (session, surface)
        };
        #[cfg(target_arch = "wasm32")]
        let (session, surface) = {
            let (mut execution, surface) = Execution::open(game, &shared, receiver)?;
            execution.host.restore_window_mode();
            (
                Box::new(Session {
                    callbacks,
                    shared,
                    commands,
                    worker: None,
                    execution: std::cell::RefCell::new(Some(execution)),
                    _files: files,
                    output: audio_output,
                }),
                surface,
            )
        };
        unsafe {
            output.write(abi::OpenResult {
                session: Box::into_raw(session).cast(),
                context_epoch: 1,
                output_epoch: 1,
                surface,
            })
        };
        Ok(())
    })
}

struct GameRequest {
    captions: Option<crate::host::Captions>,
    root: PathBuf,
    encoding: Option<String>,
    media: Option<PathBuf>,
    skip_launcher_validation: bool,
    skip_legacy_system_ui: bool,
    output: OutputRequest,
    translation: Option<crate::host::Translation>,
}

struct Execution {
    host: Host,
    commands: Receiver<Command>,
    start: Instant,
    paused: bool,
}

impl Execution {
    fn open(
        game: GameRequest,
        shared: &Shared,
        commands: Receiver<Command>,
    ) -> Result<(Self, abi::SurfaceInfo), NativeFailure> {
        let mut host = Host::open(&game.root).map_err(runtime_error)?;
        host.set_text_encoding(game.encoding.as_deref().unwrap_or("cp932"))
            .map_err(runtime_error)?;
        host.configure_audio(shared.audio.clone());
        host.configure_window(Arc::clone(&shared.services));
        host.configure_translation(game.translation);
        host.captions = game.captions;
        host.configure_media(game.media);
        host.configure_launcher(game.skip_launcher_validation, game.skip_legacy_system_ui);
        let (width, height) = host.display_size();
        let raster = host.configure_output(game.output).map_err(runtime_error)?;
        let info = surface_info(abi::Extent { width, height }, raster);
        info.validate().map_err(failure)?;
        shared
            .surface
            .set(info)
            .map_err(|_| failure(abi::INVALID_STATE))?;
        Ok((
            Self {
                host,
                commands,
                start: Instant::now(),
                paused: false,
            },
            info,
        ))
    }

    // Both the owner thread and the cooperative browser pump use this budget.
    fn advance(&mut self, shared: &Shared) -> Result<Option<bool>, NativeFailure> {
        let Self {
            host,
            commands,
            start,
            paused,
        } = self;
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Input(input) => host.receive_input(input),
                Command::Story(action) => {
                    if !*paused {
                        host.open_session_action(action).map_err(runtime_error)?;
                    }
                }
                Command::Control(control) => {
                    *paused = control == abi::CONTROL_PAUSE;
                    host.set_suspended(*paused);
                    shared
                        .state
                        .lock()
                        .map_err(|_| failure(abi::PANICKED))?
                        .state = if *paused {
                        abi::SESSION_PAUSED
                    } else {
                        abi::SESSION_RUNNING
                    };
                }
            }
        }
        let mut yielded = false;
        if !*paused {
            for _ in 0..64 {
                let step = host.advance(2048).map_err(runtime_error)?;
                if let Some(surface) = host.graphics().presented() {
                    let mut published = shared
                        .published
                        .lock()
                        .map_err(|_| failure(abi::PANICKED))?;
                    if published
                        .as_ref()
                        .is_none_or(|old| !Arc::ptr_eq(&old.pixels, surface))
                    {
                        let frame = Published {
                            pixels: surface.clone(),
                            generation: published.as_ref().map_or(1, |old| old.generation + 1),
                            time_ns: start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
                        };
                        *published = Some(frame);
                    }
                }
                match step {
                    Step::BudgetExhausted => {}
                    Step::Yield => {
                        yielded = true;
                        break;
                    }
                    Step::Finished => {
                        if !host.graphics().has_presented() {
                            return Err(NativeFailure::new(
                                abi::CORE_ERROR,
                                "SHINKI_EMU_LUCIFEN_NO_FRAME",
                                "Lucifen exited before presenting a frame",
                            ));
                        }
                        host.drain_audio().map_err(runtime_error)?;
                        host.save_settings().map_err(runtime_error)?;
                        return Ok(None);
                    }
                    Step::Calling(call) => {
                        return Err(NativeFailure::new(
                            abi::UNSUPPORTED,
                            "SHINKI_EMU_LUCIFEN_NATIVE_CALL",
                            format!("Unsupported Lucifen native call {}", call.function),
                        ));
                    }
                }
            }
        }
        shared.story_actions_available.store(
            if yielded {
                host.session_actions_available()
            } else {
                0
            },
            Ordering::Release,
        );
        Ok(Some(yielded))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run(
    game: GameRequest,
    shared: &Shared,
    ready: &SyncSender<Result<abi::SurfaceInfo, NativeFailure>>,
    commands: Receiver<Command>,
) -> Result<(), NativeFailure> {
    let (mut execution, info) = Execution::open(game, shared, commands)?;
    let _ = ready.try_send(Ok(info));
    execution.host.restore_window_mode();
    let frame_period = Duration::from_nanos(1_000_000_000 / 120);
    let mut frame_deadline = Instant::now();
    while !shared.services.is_cancelled() {
        let Some(yielded) = execution.advance(shared)? else {
            return Ok(());
        };
        if execution.paused {
            thread::park();
            frame_deadline = Instant::now();
        } else if yielded {
            let now = Instant::now();
            frame_deadline = (frame_deadline + frame_period).min(now + frame_period);
            if frame_deadline > now {
                thread::park_timeout(frame_deadline - now);
            } else {
                frame_deadline = now;
            }
        }
    }
    execution.host.save_settings().map_err(runtime_error)?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
unsafe extern "C" fn advance(
    handle: abi::Session,
    _now: u64,
    frame: *mut abi::FrameIdentity,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let session = unsafe { borrow_session(handle) }?;
        if frame.is_null() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        if session.shared.services.is_cancelled() {
            return Err(failure(abi::CANCELLED));
        }
        let mut run = session
            .execution
            .try_borrow_mut()
            .map_err(|_| failure(abi::INVALID_STATE))?;
        if let Some(exec) = run.as_mut() {
            let finished = exec.advance(&session.shared)?.is_none();
            if let Some(out) = &session.output {
                session.shared.audio.pump(out).map_err(failure)?;
            }
            if finished {
                *run = None;
                session
                    .shared
                    .state
                    .lock()
                    .map_err(|_| failure(abi::PANICKED))?
                    .state = abi::SESSION_FINISHED;
            }
        }
        let generation = session
            .shared
            .published
            .lock()
            .map_err(|_| failure(abi::PANICKED))?
            .as_ref()
            .map_or(0, |v| v.generation);
        unsafe {
            frame.write(abi::FrameIdentity {
                session_epoch: session.shared.services.session,
                output_epoch: 1,
                generation,
            })
        };
        Ok(())
    })
}

unsafe extern "C" fn input(
    session: abi::Session,
    events: *const abi::InputEvent,
    count: usize,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let session = unsafe { borrow_session(session) }?;
        let events = unsafe { abi::borrowed_array(events, count, 256) }.map_err(failure)?;
        let info = session
            .shared
            .surface
            .get()
            .ok_or_else(|| failure(abi::INVALID_STATE))?;
        let logical = roukaku_media_core::Extent2D {
            width: info.logical.width,
            height: info.logical.height,
        };
        let raster = roukaku_media_core::Extent2D {
            width: info.raster.width,
            height: info.raster.height,
        };
        let canvas =
            StageCanvas::new(logical, raster).map_err(|_| failure(abi::INVALID_ARGUMENT))?;
        let input = unsafe {
            shinki_emu_sdk::native_input::translate(&session.shared.services, &canvas, events)
        }
        .map_err(failure)?;
        session
            .commands
            .try_send(Command::Input(input))
            .map_err(|_| failure(abi::CAPACITY))?;
        if let Some(worker) = &session.worker {
            worker.thread().unpark();
        }
        Ok(())
    })
}

unsafe extern "C" fn control(
    session: abi::Session,
    command: u32,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let session = unsafe { borrow_session(session) }?;
        // The cooperative host stops pumping while paused. Queueing both
        // controls would charge the entire pause to the next movie tick.
        #[cfg(target_arch = "wasm32")]
        if matches!(command, abi::CONTROL_PAUSE | abi::CONTROL_RESUME) {
            let mut run = session
                .execution
                .try_borrow_mut()
                .map_err(|_| failure(abi::INVALID_STATE))?;
            // Manager can still inspect the last frame after a short script
            // finishes. Pause/resume must leave SESSION_FINISHED intact.
            let Some(exec) = run.as_mut() else {
                return Ok(());
            };
            exec.paused = command == abi::CONTROL_PAUSE;
            exec.host.set_suspended(exec.paused);
            session
                .shared
                .state
                .lock()
                .map_err(|_| failure(abi::PANICKED))?
                .state = if exec.paused {
                abi::SESSION_PAUSED
            } else {
                abi::SESSION_RUNNING
            };
            return Ok(());
        }
        let command = match command {
            abi::CONTROL_PAUSE | abi::CONTROL_RESUME => Command::Control(command),
            MENU_SAVE => Command::Story(StoryAction::Save),
            MENU_LOAD => Command::Story(StoryAction::Load),
            MENU_TITLE => Command::Story(StoryAction::ReturnToTitle),
            MENU_QUIT => Command::Story(StoryAction::Quit),
            _ => return Err(failure(abi::UNSUPPORTED)),
        };
        if let Command::Story(action) = command
            && session
                .shared
                .story_actions_available
                .try_update(Ordering::AcqRel, Ordering::Acquire, |available| {
                    (available & action.bit() != 0).then_some(0)
                })
                .is_err()
        {
            return Err(NativeFailure::new(
                abi::INVALID_STATE,
                "SHINKI_EMU_LUCIFEN_STORY_ACTION_UNAVAILABLE",
                "This action is unavailable at the current story position or while a dialog is open",
            ));
        }
        session
            .commands
            .try_send(command)
            .map_err(|_| failure(abi::CAPACITY))?;
        if let Some(worker) = &session.worker {
            worker.thread().unpark();
        }
        Ok(())
    })
}

unsafe extern "C" fn state(
    session: abi::Session,
    output: *mut abi::SessionState,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if output.is_null() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        let session = unsafe { borrow_session(session) }?;
        let mut state = *session
            .shared
            .state
            .lock()
            .map_err(|_| failure(abi::PANICKED))?;
        state.context_epoch = session.shared.services.epoch.load(Ordering::Acquire);
        unsafe { output.write(state) };
        Ok(())
    })
}

unsafe extern "C" fn frame(
    session: abi::Session,
    after: abi::FrameIdentity,
    output: *mut abi::FrameSurface,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if output.is_null() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        let session = unsafe { borrow_session(session) }?;
        let published = session
            .shared
            .published
            .lock()
            .map_err(|_| failure(abi::PANICKED))?;
        let frame = published.as_ref();
        let info = session
            .shared
            .surface
            .get()
            .copied()
            .ok_or_else(|| failure(abi::INVALID_STATE))?;
        let identity = abi::FrameIdentity {
            session_epoch: session.shared.services.session,
            output_epoch: 1,
            generation: frame.map_or(0, |frame| frame.generation),
        };
        if let Some(frame) = frame
            && (frame.pixels.width != info.raster.width
                || frame.pixels.height != info.raster.height)
        {
            return Err(failure(abi::INVALID_STATE));
        }
        let surface = abi::FrameSurface::snapshot(
            after,
            identity,
            info,
            frame.map_or(0, |f| f.time_ns),
            || native::lease_cpu(&frame?.pixels, &session.shared.leases, |p| p.pixels()),
        );
        unsafe { output.write(surface) };
        Ok(())
    })
}

unsafe extern "C" fn cancel(session: abi::Session) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Ok(session) = unsafe { borrow_session(session) } {
            session.shared.cancel();
            if let Some(worker) = &session.worker {
                worker.thread().unpark();
            }
        }
    }));
}

unsafe extern "C" fn close(session: abi::Session, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        if session.is_null() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        drop(unsafe { Box::from_raw(session.cast::<Session>()) });
        Ok(())
    })
}

// Owner-thread entry points. The host immediately copies replies into its mailbox.
const METHODS: &[abi::CallbackMethodV1] = &[
    abi::CallbackMethodV1::new(b"can_save", 1, abi::CALLBACK_PURE),
    abi::CallbackMethodV1::new(b"open_save_menu", 1, 0),
];
const ENDPOINT: &abi::CallbackV1 = &abi::CallbackV1 {
    header: abi::CallbackV1::HEADER,
    context: std::ptr::null_mut(),
    methods: METHODS.as_ptr(),
    count: METHODS.len(),
    callback: Some(callback),
};

unsafe extern "C" fn callback(
    handle: abi::Session,
    raw: *const abi::CallbackMessageV1,
) -> abi::Status {
    boundary(std::ptr::null_mut(), || {
        let session = unsafe { borrow_session(handle) }?;
        let msg = unsafe { raw.as_ref() }.ok_or_else(|| failure(abi::INVALID_ARGUMENT))?;
        let services = &session.shared.services;
        unsafe {
            msg.check(
                services.session,
                services.epoch.load(Ordering::Acquire),
                METHODS,
            )
        }
        .map_err(failure)?;
        if msg.kind == abi::CALLBACK_CANCEL {
            return Ok(());
        }
        if msg.kind != abi::CALLBACK_CALL {
            return Err(failure(abi::UNSUPPORTED));
        }
        let host = session.callbacks.ok_or_else(|| failure(abi::UNSUPPORTED))?;
        let reply = host
            .callback
            .ok_or_else(|| failure(abi::INVALID_ARGUMENT))?;
        let (status, value) = match msg.method {
            0 => (
                abi::OK,
                session
                    .shared
                    .story_actions_available
                    .load(Ordering::Acquire)
                    & StoryAction::Save.bit()
                    != 0,
            ),
            1 => {
                let status = unsafe { control(handle, MENU_SAVE, std::ptr::null_mut()) };
                (status, status == abi::OK)
            }
            _ => return Err(failure(abi::UNSUPPORTED)),
        };
        let result = abi::CallbackMessageV1 {
            kind: abi::CALLBACK_RETURN,
            status,
            payload: abi::Bytes::from_static(if value { b"true" } else { b"false" }),
            ..*msg
        };
        let rc = unsafe { reply(host.context, &result) };
        if rc == abi::OK {
            Ok(())
        } else {
            Err(failure(rc))
        }
    })
}

unsafe extern "C" fn extension(
    name: abi::Bytes,
    version: u32,
    output: *mut *const std::ffi::c_void,
) -> abi::Status {
    unsafe { abi::extensions_v1(resolve_v1, name, version, output) }
}

unsafe extern "C" fn resolve_v1(
    name: abi::Bytes,
    version: u32,
    output: *mut *const c_void,
) -> abi::Status {
    if output.is_null() {
        return abi::INVALID_ARGUMENT;
    }
    unsafe { output.write(std::ptr::null()) };
    let name = match unsafe { name.as_slice(usize::MAX) } {
        Ok(name) => name,
        Err(status) => return status,
    };
    #[cfg(target_arch = "wasm32")]
    if name == abi::AUDIO_OUTPUT_EXTENSION && version == abi::AUDIO_OUTPUT_VERSION {
        unsafe { output.write(std::ptr::addr_of!(abi::AUDIO_OUTPUT_MARKER).cast()) };
        return abi::OK;
    }
    unsafe extern "C" fn set_paused(
        session: abi::Session,
        paused: u32,
        error: *mut abi::Error,
    ) -> abi::Status {
        let cmd = match paused {
            0 => abi::CONTROL_RESUME,
            1 => abi::CONTROL_PAUSE,
            _ => return abi::INVALID_ARGUMENT,
        };
        unsafe { control(session, cmd, error) }
    }
    const PAUSE: abi::SessionPauseV1 = abi::SessionPauseV1 {
        header: abi::SessionPauseV1::HEADER,
        set_paused: Some(set_paused),
    };
    const STANDARD: abi::StandardExtensions =
        abi::standard_extensions!(Some(initialize), None, Some(control), Some(frame));
    if let Some(table) = STANDARD.resolve(name, version) {
        unsafe { output.write(table) };
        return abi::OK;
    }
    #[cfg(target_arch = "wasm32")]
    if name == abi::COOPERATIVE_PUMP_EXTENSION && version == 1 {
        static PUMP: abi::CooperativePumpV1 = abi::CooperativePumpV1 {
            header: abi::CooperativePumpV1::HEADER,
            advance: Some(advance),
        };
        unsafe { output.write(std::ptr::from_ref(&PUMP).cast()) };
        return abi::OK;
    }
    if name == abi::CALLBACK_EXTENSION && version == 1 {
        unsafe { output.write(std::ptr::from_ref(ENDPOINT).cast()) };
        return abi::OK;
    }
    if name == abi::SESSION_PAUSE_EXTENSION && version == abi::SESSION_PAUSE_VERSION {
        unsafe { output.write(std::ptr::from_ref(&PAUSE).cast()) };
        return abi::OK;
    }
    #[cfg(all(target_os = "android", feature = "dynamic-plugin-export"))]
    if name == abi::ANDROID_CONTEXT_EXTENSION && version == abi::ANDROID_CONTEXT_VERSION {
        unsafe { output.write(std::ptr::from_ref(&ANDROID_CONTEXT).cast()) };
        return abi::OK;
    }
    if name == abi::SESSION_MENU_EXTENSION && version == abi::SESSION_MENU_VERSION {
        unsafe { output.write(std::ptr::from_ref(&SESSION_MENU).cast()) };
        return abi::OK;
    }
    if name != abi::PATCH_TRANSFORM_EXTENSION || version != abi::PATCH_TRANSFORM_VERSION {
        return abi::UNSUPPORTED;
    }
    unsafe { output.write(std::ptr::from_ref(&PATCH_TRANSFORM).cast()) };
    abi::OK
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum SobTextEncoding {
    Cp932,
    Gbk,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SobTextReplacement<'a> {
    image_offset: u32,
    encoding: SobTextEncoding,
    #[serde(borrow)]
    expected: Cow<'a, str>,
    #[serde(borrow)]
    replacement: Cow<'a, str>,
}

unsafe extern "C" fn transform(
    operation: abi::Bytes,
    input: abi::Bytes,
    parameters: abi::Bytes,
    context: *mut c_void,
    write: Option<abi::PatchWrite>,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let operation =
            unsafe { operation.as_slice(abi::MAX_PATCH_OPERATION_BYTES) }.map_err(failure)?;
        if operation.is_empty() || !operation.is_ascii() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        if operation != b"sob.replace-text" {
            return Err(failure(abi::UNSUPPORTED));
        }
        let invalid = |message| {
            NativeFailure::new(
                abi::INVALID_ARGUMENT,
                "SHINKI_EMU_LUCIFEN_SOB_PATCH",
                message,
            )
        };
        let write = write.ok_or_else(|| failure(abi::INVALID_ARGUMENT))?;
        let input = unsafe { input.as_slice(usize::MAX) }.map_err(failure)?;
        let parameters =
            unsafe { parameters.as_slice(abi::MAX_PATCH_PARAMETERS_BYTES) }.map_err(failure)?;
        let request: SobTextReplacement<'_> = serde_json::from_slice(parameters)
            .map_err(|_| invalid("invalid SOB text replacement parameters"))?;
        let sob = Sob::parse(input).map_err(|_| invalid("invalid SOB module sections"))?;
        let image_offset = request.image_offset as usize;
        let tail = sob
            .code_and_data
            .get(image_offset..)
            .filter(|_| image_offset >= sob.code.len())
            .ok_or_else(|| invalid("SOB text offset is outside the image data section"))?;
        let encoding = match request.encoding {
            SobTextEncoding::Cp932 => encoding_rs::SHIFT_JIS,
            SobTextEncoding::Gbk => encoding_rs::GBK,
        };
        if request.expected.is_empty()
            || request.expected.contains('\0')
            || request.replacement.contains('\0')
        {
            return Err(invalid("SOB text must be nonempty and cannot contain NUL"));
        }
        let (expected, _, expected_errors) = encoding.encode(&request.expected);
        let (replacement, _, replacement_errors) = encoding.encode(&request.replacement);
        if expected_errors || replacement_errors || expected.len() != replacement.len() {
            return Err(invalid(
                "SOB replacement must be representable and preserve the encoded byte length",
            ));
        }
        if !tail
            .strip_prefix(expected.as_ref())
            .is_some_and(|rest| rest.first() == Some(&0))
        {
            return Err(invalid(
                "SOB text does not match the expected NUL-terminated bytes",
            ));
        }

        // `tail` is borrowed from the original input. Keep the header, relocation
        // table, code, terminator, and all remaining bytes in their original positions.
        let start = tail.as_ptr().addr() - input.as_ptr().addr();
        for chunk in [
            &input[..start],
            replacement.as_ref(),
            &input[start + expected.len()..],
        ] {
            let status = unsafe { write(context, abi::Bytes::new(chunk)) };
            if status != abi::OK {
                return Err(NativeFailure::new(
                    status,
                    "SHINKI_EMU_LUCIFEN_PATCH_SINK",
                    "Lucifen patch output was rejected",
                ));
            }
        }
        Ok(())
    })
}

#[cfg(all(test, not(any(target_env = "ohos", target_arch = "wasm32"))))]
mod tests;

#[cfg(test)]
#[test]
fn hardware_compositing_defaults_to_enabled() {
    let field = CONFIGURATION
        .iter()
        .find(|field| unsafe { field.id.text(64) }.unwrap() == HARDWARE_COMPOSITING);
    assert_eq!(field.unwrap().default_value.integer, 1);
}

/// # Safety
/// The Web adapter passes the live session and a writable interleaved stereo buffer.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shinki_lucifen_pcm(
    handle: abi::Session,
    out: *mut f32,
    frames: usize,
) -> abi::Status {
    boundary(std::ptr::null_mut(), || {
        if frames > 65536 || out.is_null() || !out.is_aligned() {
            return Err(failure(abi::INVALID_ARGUMENT));
        }
        let session = unsafe { borrow_session(handle) }?;
        if session.output.is_some() {
            return Err(failure(abi::INVALID_STATE));
        }
        let samples = unsafe { std::slice::from_raw_parts_mut(out, frames * 2) };
        session.shared.audio.render(samples).map_err(runtime_error)
    })
}
