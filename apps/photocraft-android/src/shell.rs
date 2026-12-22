//! Android `eframe` shell hosting [`PhotocraftApp`].

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
use egui::{Event, Key, Modifiers};
use photocraft_engine::Session;
use photocraft_ui_egui::{FileStamp, OsEvent, PhotocraftApp, Services};
use winit::platform::android::activity::{AndroidApp, AndroidAppWaker};

use crate::files::AndroidFiles;
use crate::jni_bridge::{self, JniSafBridge};
use crate::stylus::{AndroidPointers, MotionBatch};
use crate::touch_modifiers::TouchModifiersState;

pub struct ShellHub {
    pointers: Mutex<AndroidPointers>,
    ime_events: Mutex<Vec<Event>>,
    files: Mutex<Option<Arc<AndroidFiles>>>,
    launch_opens: Mutex<Vec<(PathBuf, String)>>,
    ctx: Mutex<Option<egui::Context>>,
    waker: Mutex<Option<AndroidAppWaker>>,
    safe_area_px: Mutex<[f32; 4]>,
    hardware_keyboard: AtomicBool,
    pause_flush: AtomicBool,
}

static HUB: OnceLock<Arc<ShellHub>> = OnceLock::new();

pub fn hub() -> Arc<ShellHub> {
    Arc::clone(HUB.get_or_init(|| {
        Arc::new(ShellHub {
            pointers: Mutex::new(AndroidPointers::default()),
            ime_events: Mutex::new(Vec::new()),
            files: Mutex::new(None),
            launch_opens: Mutex::new(Vec::new()),
            ctx: Mutex::new(None),
            waker: Mutex::new(None),
            safe_area_px: Mutex::new([0.0; 4]),
            hardware_keyboard: AtomicBool::new(false),
            pause_flush: AtomicBool::new(false),
        })
    }))
}

impl ShellHub {
    pub fn set_waker(&self, waker: AndroidAppWaker) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(waker);
    }

    pub fn wake(&self) {
        if let Some(ctx) = self.ctx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            ctx.request_repaint();
        }
        if let Some(waker) = self.waker.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            waker.wake();
        }
    }

    pub fn push_motion(&self, batch: MotionBatch) {
        self.pointers.lock().unwrap_or_else(|e| e.into_inner()).push_batch(batch);
        self.wake();
    }

    pub fn push_text_commit(&self, text: String) {
        if !text.is_empty() {
            self.ime_events.lock().unwrap_or_else(|e| e.into_inner()).push(Event::Text(text));
            self.wake();
        }
    }

    pub fn push_key(&self, key_code: i32, pressed: bool, meta_state: i32) {
        let Some(key) = android_key_to_egui(key_code) else { return };
        let modifiers = android_meta_to_modifiers(meta_state);
        if pressed
            && key == Key::V
            && modifiers.ctrl
            && let Some(text) = jni_bridge::get_clipboard_text()
            && !text.is_empty()
        {
            self.ime_events.lock().unwrap_or_else(|e| e.into_inner()).push(Event::Paste(text));
        }
        self.ime_events.lock().unwrap_or_else(|e| e.into_inner()).push(Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
        self.wake();
    }

    pub fn set_files(&self, files: Arc<AndroidFiles>) {
        *self.files.lock().unwrap_or_else(|e| e.into_inner()) = Some(files);
    }

    pub fn files(&self) -> Option<Arc<AndroidFiles>> {
        self.files.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn push_launch_opens(&self, pairs: Vec<(PathBuf, String)>) {
        if !pairs.is_empty() {
            self.launch_opens.lock().unwrap_or_else(|e| e.into_inner()).extend(pairs);
            self.wake();
        }
    }

    pub fn take_launch_opens(&self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut *self.launch_opens.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn set_safe_area_insets(&self, insets_px: [f32; 4]) {
        *self.safe_area_px.lock().unwrap_or_else(|e| e.into_inner()) = insets_px;
        self.wake();
    }

    pub fn set_hardware_keyboard(&self, connected: bool) {
        self.hardware_keyboard.store(connected, Ordering::Relaxed);
        self.wake();
    }

    pub fn hardware_keyboard(&self) -> bool {
        self.hardware_keyboard.load(Ordering::Relaxed)
    }

    pub fn request_pause_flush(&self) {
        self.pause_flush.store(true, Ordering::Relaxed);
        self.wake();
    }

    pub fn take_pause_flush(&self) -> bool {
        self.pause_flush.swap(false, Ordering::Relaxed)
    }
}

pub fn run_android(android_app: AndroidApp) -> Result<(), String> {
    let hub = hub();
    hub.set_waker(android_app.create_waker());
    let data_root = android_app.internal_data_path();
    let tm_prefs_path = data_root.as_ref().map(|p| p.join("touch_modifiers.cfg"));
    let config_dir = data_root.map(|p| p.join("config"));
    let mut wgpu_options = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(create) = &mut wgpu_options.wgpu_setup {
        create.instance_descriptor.backends = eframe::wgpu::Backends::VULKAN | eframe::wgpu::Backends::GL;
    }
    let options = eframe::NativeOptions { android_app: Some(android_app), wgpu_options, ..Default::default() };
    eframe::run_native(
        "PhotoCraft",
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            *hub.ctx.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
            let pen = hub.pointers.lock().unwrap_or_else(|e| e.into_inner()).pen_source();
            photocraft_ui_egui::theme::install_runtime_with_pen(ctx, None, config_dir.as_deref(), Some(pen));
            egui_extras::install_image_loaders(ctx);
            ctx.all_styles_mut(|s| {
                s.interaction.selectable_labels = false;
            });
            let wake_hub = Arc::clone(&hub);
            let files = Arc::new(AndroidFiles::new(Arc::new(JniSafBridge), Arc::new(move || wake_hub.wake())));
            hub.set_files(Arc::clone(&files));
            let services = build_services(files, Arc::clone(&hub), config_dir.as_deref());
            let app = PhotocraftApp::with_context(ctx.clone(), Session::new(), services);
            let mut touch_mods = TouchModifiersState::default();
            if let Some(ref p) = tm_prefs_path {
                touch_mods.load_prefs(p);
            }
            touch_mods.set_hardware_keyboard(hub.hardware_keyboard());
            Ok(Box::new(AndroidShell { app, hub: Arc::clone(&hub), ime_open: false, touch_mods, tm_prefs_path }))
        }),
    )
    .map_err(|e| format!("eframe Android error: {e}"))
}

fn build_services(files: Arc<AndroidFiles>, hub: Arc<ShellHub>, config_dir: Option<&Path>) -> Services {
    let write_files = Arc::clone(&files);
    let os_files = Arc::clone(&files);
    let os_hub = Arc::clone(&hub);
    let settings = craft::settings::SettingsStore::open_with(photocraft_engine::prefs::store_options(config_dir));

    Services {
        files: Some(files as Arc<dyn craft::host::Files>),
        settings: Some(settings),
        import: Some(Box::new(|name, bytes, opts| {
            photocraft_io::import_with_options(name, bytes, opts).map(|r| (r.document, r.warnings)).map_err(|e| e.to_string())
        })),
        export: Some(Box::new(|doc, path, settings| {
            photocraft_io::export(doc, path, &settings.io_options()).map(|r| (r.bytes, r.warnings)).map_err(|e| e.to_string())
        })),
        write: Some(Box::new(move |path, bytes| write_files.write_bytes(Path::new(path), bytes).map_err(|e| e.to_string()))),
        write_new: Some(Box::new(write_new_noreplace)),
        file_stamp: Some(Box::new(|path: &str| {
            let meta = std::fs::metadata(path).ok()?;
            Some(FileStamp { len: meta.len(), modified: meta.modified().ok() })
        })),
        append_text: Some(Box::new(|path: &str, text: &str| {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
            f.write_all(text.as_bytes()).map_err(|e| e.to_string())
        })),
        open_url: Some(Box::new(jni_bridge::open_url)),
        clipboard_get_svg: Some(Box::new(read_svg_clipboard)),
        clipboard_get_image: Some(Box::new(read_svg_raster_clipboard)),
        os_events: Some(Box::new(move || {
            let queued = os_hub.take_launch_opens();
            if queued.is_empty() {
                return Vec::new();
            }
            let mut paths = Vec::with_capacity(queued.len());
            for (path, uri) in queued {
                os_files.register_uri_mapping(path.clone(), uri);
                if let Some(s) = path.to_str() {
                    paths.push(s.to_string());
                }
            }
            if paths.is_empty() { Vec::new() } else { vec![OsEvent::Open(paths)] }
        })),
        ..Default::default()
    }
}

fn write_new_noreplace(path: &str, bytes: &[u8]) -> Result<(), String> {
    let p = Path::new(path);
    if let Some(parent) = p.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("{path}: {e}"))?;
    }
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(p).map_err(|e| format!("{path}: {e}"))?;
    file.write_all(bytes).map_err(|e| format!("{path}: {e}"))
}

fn read_svg_clipboard() -> Result<Option<Vec<u8>>, String> {
    let Some(text) = jni_bridge::get_clipboard_text() else {
        return Ok(None);
    };
    if !photocraft_io::svg::is_svg(text.as_bytes()) {
        return Ok(None);
    }
    if text.len() > (16 << 20) {
        return Err("SVG clipboard data exceeds the 16 MiB limit".into());
    }
    Ok(Some(text.into_bytes()))
}

fn read_svg_raster_clipboard() -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    let Some(text) = jni_bridge::get_clipboard_text() else {
        return Ok(None);
    };
    if text.len() > (16 << 20) || !photocraft_io::svg::is_svg(text.as_bytes()) {
        return Ok(None);
    }
    Ok(photocraft_io::svg::rasterize_rgba8(text.as_bytes()).ok())
}

struct AndroidShell {
    app: Box<PhotocraftApp>,
    hub: Arc<ShellHub>,
    ime_open: bool,
    touch_mods: TouchModifiersState,
    tm_prefs_path: Option<PathBuf>,
}

impl eframe::App for AndroidShell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.hub.take_pause_flush()
            && let Some(ref p) = self.tm_prefs_path
        {
            self.touch_mods.save_prefs(p);
        }
        eframe::App::logic(&mut self.app, ctx, frame);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let ppp = ctx.pixels_per_point();
        let scale = if ppp.is_finite() && ppp > 0.0 { ppp } else { 1.0 };
        let [l, t, r, b] = *self.hub.safe_area_px.lock().unwrap_or_else(|e| e.into_inner());
        raw.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { left: l / scale, top: t / scale, right: r / scale, bottom: b / scale }));
        let (mut ptr_events, radial_pos, ptr_haptics) = {
            let mut p = self.hub.pointers.lock().unwrap_or_else(|e| e.into_inner());
            let evs = p.drain_events(scale);
            let rad = p.take_radial_trigger();
            let haps = p.take_haptics();
            (evs, rad, haps)
        };
        raw.events.append(&mut ptr_events);
        if let Some(pos) = radial_pos {
            self.touch_mods.toggle_radial(pos);
        }
        for kind in ptr_haptics {
            jni_bridge::perform_haptic(kind);
        }
        raw.events.append(&mut self.hub.ime_events.lock().unwrap_or_else(|e| e.into_inner()));
        self.touch_mods.set_hardware_keyboard(self.hub.hardware_keyboard());
        self.touch_mods.apply_to_raw_input(raw);
        eframe::App::raw_input_hook(&mut self.app, ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let narrow = ui.ctx().content_rect().width() < 860.0;
        self.touch_mods.compact = narrow;
        ui.ctx().all_styles_mut(|s| {
            s.interaction.selectable_labels = false;
            s.interaction.resize_grab_radius_side = 12.0;
            s.interaction.resize_grab_radius_corner = 16.0;
            s.spacing.interact_size.y = s.spacing.interact_size.y.max(if narrow { 25.0 } else { 28.0 });
            s.spacing.scroll.bar_width = if narrow { 10.0 } else { 12.0 };
            s.spacing.scroll.floating_width = if narrow { 8.0 } else { 10.0 };
        });
        let remaining = self.touch_mods.show_docked(ui, ui.max_rect());
        let mut app_ui = ui.new_child(egui::UiBuilder::new().max_rect(remaining).id_salt("pc_app_body"));
        eframe::App::ui(&mut self.app, &mut app_ui, frame);
        self.touch_mods.show_overlay(ui.ctx(), ui.visuals());
        for kind in self.touch_mods.take_haptics() {
            jni_bridge::perform_haptic(kind);
        }
        if self.touch_mods.font_folder_requested {
            self.touch_mods.font_folder_requested = false;
            jni_bridge::open_shared_fonts_picker();
        }
        if let Some(action) = self.touch_mods.link_action_requested.take() {
            jni_bridge::handle_link_action(action);
        }
        if self.touch_mods.dirty
            && let Some(ref p) = self.tm_prefs_path
        {
            self.touch_mods.save_prefs(p);
        }
        let egui_wants_kb = ui.ctx().egui_wants_keyboard_input();
        let hw_kb = self.hub.hardware_keyboard();
        let (wants_ime, copied) = ui.ctx().output(|o| {
            let copied = o.commands.iter().find_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
            ((o.ime.is_some() || egui_wants_kb) && !hw_kb, copied)
        });
        if let Some(text) = copied {
            let _ = jni_bridge::set_clipboard_text(&text);
        }
        if wants_ime != self.ime_open {
            self.ime_open = wants_ime;
            jni_bridge::set_soft_keyboard_visible(wants_ime);
        }
        if self.hub.pointers.lock().unwrap_or_else(|e| e.into_inner()).has_pending_timer() {
            ui.ctx().request_repaint_after(Duration::from_millis(20));
        }
    }

    fn on_exit(&mut self) {
        eframe::App::on_exit(&mut self.app);
    }
}

fn android_meta_to_modifiers(meta: i32) -> Modifiers {
    Modifiers { alt: meta & 2 != 0, ctrl: meta & 0x1000 != 0, shift: meta & 1 != 0, mac_cmd: meta & 0x1000 != 0, command: meta & 0x1000 != 0 }
}

fn android_key_to_egui(code: i32) -> Option<Key> {
    match code {
        67 => Some(Key::Backspace),
        66 | 160 => Some(Key::Enter),
        61 => Some(Key::Tab),
        62 => Some(Key::Space),
        111 => Some(Key::Escape),
        112 => Some(Key::Delete),
        19 => Some(Key::ArrowUp),
        20 => Some(Key::ArrowDown),
        21 => Some(Key::ArrowLeft),
        22 => Some(Key::ArrowRight),
        55 => Some(Key::Comma),
        56 => Some(Key::Period),
        69 => Some(Key::Minus),
        70 => Some(Key::Equals),
        71 => Some(Key::OpenBracket),
        72 => Some(Key::CloseBracket),
        73 => Some(Key::Backslash),
        74 => Some(Key::Semicolon),
        75 => Some(Key::Quote),
        76 => Some(Key::Slash),
        81 => Some(Key::Plus),
        92 => Some(Key::PageUp),
        93 => Some(Key::PageDown),
        131..=142 => function_key((code - 131) as u8),
        122 => Some(Key::Home),
        123 => Some(Key::End),
        29..=54 => [
            Key::A,
            Key::B,
            Key::C,
            Key::D,
            Key::E,
            Key::F,
            Key::G,
            Key::H,
            Key::I,
            Key::J,
            Key::K,
            Key::L,
            Key::M,
            Key::N,
            Key::O,
            Key::P,
            Key::Q,
            Key::R,
            Key::S,
            Key::T,
            Key::U,
            Key::V,
            Key::W,
            Key::X,
            Key::Y,
            Key::Z,
        ]
        .get((code - 29) as usize)
        .copied(),
        7..=16 => {
            [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].get((code - 7) as usize).copied()
        }
        _ => None,
    }
}

fn function_key(offset: u8) -> Option<Key> {
    const FKEYS: [Key; 12] = [
        Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6,
        Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
    ];
    FKEYS.get(offset as usize).copied()
}
