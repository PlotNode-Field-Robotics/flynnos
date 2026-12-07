//! PORTAL: the FlynnOS Mac shell. A native GPU window that draws the
//! ratatui grid from `flynnos-ui-tui` (screens written once) with
//! IBM Plex Mono, driven by `flynnos-ui-core` (event -> update -> view).
//!
//! ```text
//! portal [--config flynnos.toml] open the window (live against ARCADE)
//! portal --screenshot out.ppm    render one frame off-screen and exit
//!        [--size 1440x900] [--scale 2] [--screen boot|main] [--keys "f"]
//! portal --tour steps.txt --out DIR   one frame per step of a key tour
//! portal --sweep --out DIR            press every bound key in every state (sweep.rs)
//! ```
//!
//! The renderer is our own small wgpu cell renderer (see `gpu.rs`): the
//! ratatui-wgpu crate pulls rustybuzz and ttf-parser, which carry RustSec
//! "unmaintained" advisories that `cargo deny` refuses.

#![forbid(unsafe_code)]

mod glyphs;
mod gpu;
mod keys;
#[cfg(feature = "sweep")]
mod sweep;

use std::sync::Arc;
use std::time::{Duration, Instant};

use flynnos_ui_core::theme::apca_lc;
use flynnos_ui_core::{BootCheck, CheckState, Effect, Event, KeySeq, Model, Role, ScreenVm, Theme};
use portal_live::config::TerminalConfig;
use portal_live::terminal::{self, Session};
use portal_live::{Live, LiveConfig, UiEvent};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use crate::glyphs::Glyphs;
use crate::gpu::{Renderer, build_frame};

/// The home zone (F-013) until the config file (F-017) carries it.
const DEFAULT_ZONE: &str = "America/Phoenix";

fn clock_text() -> String {
    let name = std::env::var("FLYNNOS_TIME_ZONE").unwrap_or_else(|_| DEFAULT_ZONE.to_string());
    let tz = jiff::tz::TimeZone::get(&name).unwrap_or(jiff::tz::TimeZone::UTC);
    jiff::Timestamp::now()
        .to_zoned_datetime(tz)
        .strftime("%H:%M %Z")
        .to_string()
}

/// The shell's own load-screen checks: honest lines about what is wired.
fn boot_checks(model: &mut Model, theme: &Theme, glyphs: &Glyphs, gpu: &str) {
    let lc = apca_lc(theme.color(Role::Text), theme.color(Role::Bg)).abs();
    let fallbacks = glyphs.fallback_count();
    let checks = [
        (
            "ui",
            "ui core".to_string(),
            format!("{} actions", model.registry().len()),
            CheckState::Ok,
        ),
        (
            "theme",
            format!("theme · {}", theme.name.to_lowercase()),
            format!("text Lc {lc:.0}"),
            CheckState::Ok,
        ),
        (
            "font",
            "font · IBM Plex Mono".to_string(),
            format!("{fallbacks} fallback fonts"),
            CheckState::Ok,
        ),
        ("gpu", "gpu".to_string(), gpu.to_lowercase(), CheckState::Ok),
    ];
    for (id, label, detail, state) in checks {
        model.update(Event::BootCheck(BootCheck {
            id: id.into(),
            label,
            detail,
            state,
        }));
    }
    model.update(Event::Clock(clock_text()));
}

/// Hands the worker's load-screen and service events to the UI core.
fn feed(model: &mut Model, live: &Live) {
    // once ARCADE answers, the summary Tickets panel gives way to the full view
    if let Some(full) = live.take_full_tickets() {
        model.uninstall("tickets");
        if let Err(e) = model.install(full) {
            eprintln!("portal: cannot install the tickets view: {e}");
        }
    }
    for e in live.drain() {
        model.update(match e {
            UiEvent::Boot(b) => Event::BootCheck(b),
            UiEvent::Gridd(g) => Event::Gridd(g),
        });
    }
}

/// The connector from `--config PATH` or the default `flynnos.toml`.
fn load_live_config(args: &[String]) -> LiveConfig {
    let explicit = args.iter().position(|a| a == "--config").map(|i| {
        match args.get(i + 1).filter(|v| !v.starts_with("--")) {
            Some(v) => std::path::PathBuf::from(v),
            None => {
                eprintln!("portal: --config needs a file");
                std::process::exit(2);
            }
        }
    });
    let path = explicit.or_else(portal_live::config::portal_path);
    let Some(path) = path else {
        return LiveConfig::default();
    };
    portal_live::load_config(&path).unwrap_or_else(|e| {
        eprintln!("portal: {e}");
        std::process::exit(2);
    })
}

/// Starts the worker and puts its lenses in the model.
fn go_live(model: &mut Model, cfg: LiveConfig) -> Live {
    let live = Live::start(cfg.arcade).with_data_dir(cfg.dir);
    for lens in live.lenses() {
        if let Err(e) = model.install(lens) {
            eprintln!("portal: cannot install a lens: {e}");
        }
    }
    feed(model, &live);
    live
}

/// Fits the grid to a pixel size: (cols, rows, origin offset).
fn fit(size: [u32; 2], glyphs: &Glyphs) -> (u16, u16, [f32; 2]) {
    let c = glyphs.cell;
    let cols = ((size[0] as f32 / c.w).floor() as u32).min(u32::from(u16::MAX)) as u16;
    let rows = ((size[1] as f32 / c.h).floor() as u32).min(u32::from(u16::MAX)) as u16;
    let ox = ((size[0] as f32 - f32::from(cols) * c.w) / 2.0).floor();
    let oy = ((size[1] as f32 - f32::from(rows) * c.h) / 2.0).floor();
    (cols, rows, [ox, oy])
}

/// Draws the model into a buffer and builds the GPU frame.
fn compose(
    model: &mut Model,
    theme: &Theme,
    glyphs: &mut Glyphs,
    size: [u32; 2],
    scale: f32,
) -> gpu::Frame {
    let px = f32::from(model.text_size_pt()) * scale;
    glyphs.set_px(px);
    let (cols, rows, origin) = fit(size, glyphs);
    // this window draws images: pages are asked for at its real pixel density
    model.set_cell_px(glyphs.cell.w.round() as u16, glyphs.cell.h.round() as u16);
    model.update(Event::Resize { cols, rows });
    let vm = model.view();
    let mut buf = Buffer::empty(Rect::new(0, 0, vm.cols, vm.rows));
    let info = flynnos_ui_tui::render(&vm, theme, &mut buf);
    let bg = match vm.screen {
        ScreenVm::Boot(_) => Role::BootBg,
        ScreenVm::Main(_) => Role::Bg,
    };
    glyphs.reset = false;
    let frame = build_frame(&buf, &info, theme, bg, glyphs, origin);
    if glyphs.reset {
        // The atlas filled and was cleared mid-frame: build again.
        glyphs.reset = false;
        return build_frame(&buf, &info, theme, bg, glyphs, origin);
    }
    frame
}

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

struct App {
    model: Model,
    live: Live,
    live_gen: u64,
    /// `[portal.terminal]`: where the pop-up terminal goes.
    terminal: Option<TerminalConfig>,
    /// The running pop-up terminal session, if open.
    term: Option<Session>,
    term_ver: u64,
    theme: Theme,
    glyphs: Glyphs,
    gpu: Option<Gpu>,
    /// Set when the window or GPU could not start; the process exits 1.
    failed: bool,
    mods: ModifiersState,
    started: Instant,
    last_clock: Instant,
}

impl App {
    fn new(cfg: LiveConfig) -> App {
        let mut model = Model::new();
        let terminal = cfg.terminal.clone();
        let live = go_live(&mut model, cfg);
        App {
            model,
            terminal,
            term: None,
            term_ver: 0,
            live_gen: live.generation(),
            live,
            theme: Theme::field_kit(),
            glyphs: Glyphs::new(28.0),
            gpu: None,
            failed: false,
            mods: ModifiersState::empty(),
            started: Instant::now(),
            last_clock: Instant::now(),
        }
    }

    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attrs = Window::default_attributes()
            .with_title("PORTAL · FlynnOS")
            .with_inner_size(LogicalSize::new(1440.0, 900.0))
            .with_min_inner_size(LogicalSize::new(480.0, 320.0));
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&adapter);
        // A non-sRGB target: colours blend in sRGB space like the mockups.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.remove_srgb_suffix() == *f)
            .or_else(|| caps.formats.first().copied())
            .ok_or("the surface offers no format")?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let renderer = Renderer::new(&device, format);
        let backend = adapter.get_info().backend.to_string();
        boot_checks(&mut self.model, &self.theme, &self.glyphs, &backend);
        self.gpu = Some(Gpu {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
        });
        Ok(())
    }

    fn redraw(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let scale = gpu.window.scale_factor() as f32;
        let size = [gpu.config.width, gpu.config.height];
        let frame = compose(&mut self.model, &self.theme, &mut self.glyphs, size, scale);
        gpu.renderer.upload_glyphs(&gpu.queue, &mut self.glyphs);
        let texture = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
            _ => return,
        };
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        gpu.renderer
            .draw(&gpu.device, &gpu.queue, &mut encoder, &view, size, &frame);
        gpu.queue.submit([encoder.finish()]);
        gpu.window.pre_present_notify();
        gpu.queue.present(texture);
    }

    fn apply(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        for effect in self.model.update(event) {
            match effect {
                Effect::Quit => event_loop.exit(),
                Effect::TerminalOpen => {
                    self.term = start_terminal(&mut self.model, &self.terminal);
                    self.term_ver = self.term.as_ref().map_or(0, Session::version);
                }
                Effect::TerminalClose => {
                    self.term = None;
                    self.model.update(Event::Terminal(None));
                }
                Effect::TerminalKey(k) => {
                    if let Some(t) = self.term.as_mut() {
                        t.send_key(k);
                    }
                }
            }
        }
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }
}

/// ⌘T: starts an ssh session as the owner, sized to the pop-up, and gives
/// the model its first screen (or why there is none).
fn start_terminal(model: &mut Model, cfg: &Option<TerminalConfig>) -> Option<Session> {
    let vm = model.view();
    let (cols, rows) = flynnos_ui_core::terminal_grid(vm.cols, vm.rows);
    let (screen, session) = match cfg {
        None => (terminal::not_configured(), None),
        Some(t) => {
            match terminal::command(&t.host, cols, rows)
                .and_then(|spec| Session::start(&spec, &t.host, "ssh", cols, rows))
            {
                Ok(s) => (s.screen(), Some(s)),
                Err(e) => (terminal::failed(&e), None),
            }
        }
    };
    model.update(Event::Terminal(Some(screen)));
    session
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none()
            && let Err(e) = self.init_gpu(event_loop)
        {
            eprintln!("portal: cannot open the GPU window: {e}");
            self.failed = true;
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.config.width = size.width.max(1);
                    gpu.config.height = size.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && let Some(k) = keys::map(&event, self.mods)
                {
                    self.apply(event_loop, Event::Key(k));
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        feed(&mut self.model, &self.live);
        if self.live.generation() != self.live_gen {
            self.live_gen = self.live.generation();
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
        if let Some(t) = &self.term
            && t.version() != self.term_ver
        {
            self.term_ver = t.version();
            self.model.update(Event::Terminal(Some(t.screen())));
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
        let elapsed = self.started.elapsed().as_millis() as u64;
        let was_main = self.model.on_main();
        self.model.update(Event::Tick {
            elapsed_ms: elapsed,
        });
        if self.last_clock.elapsed() >= Duration::from_secs(5) {
            self.last_clock = Instant::now();
            self.model.update(Event::Clock(clock_text()));
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
        if was_main != self.model.on_main()
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
        // Typing into the terminal must feel immediate: poll fast while it runs.
        let wait = if self.term.is_some() { 16 } else { 250 };
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(wait),
        ));
    }
}

/// `--screenshot`: one frame rendered off-screen, written as a PPM.
fn screenshot(args: &[String]) -> Result<(), String> {
    let get = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let out = get("--screenshot")
        .or_else(|| get("--tour").map(|_| String::new()))
        .ok_or("--screenshot needs a file")?;
    let (w, h) = get("--size")
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
        })
        .unwrap_or((1440, 900));
    let scale: f32 = get("--scale")
        .and_then(|s| s.parse().ok())
        .filter(|s: &f32| *s > 0.0)
        .unwrap_or(2.0);
    let size = [
        (w as f32 * scale).round().max(1.0) as u32,
        (h as f32 * scale).round().max(1.0) as u32,
    ];

    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| e.to_string())?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .map_err(|e| e.to_string())?;
    let format = wgpu::TextureFormat::Rgba8Unorm;

    let theme = Theme::field_kit();
    let mut glyphs = Glyphs::new(28.0);
    let mut model = Model::new();
    let cfg = load_live_config(args);
    let terminal_cfg = cfg.terminal.clone();
    let live = go_live(&mut model, cfg);
    let backend = adapter.get_info().backend.to_string();
    boot_checks(&mut model, &theme, &glyphs, &backend);
    // Live data: wait until every check has an answer (or 25 s), as the real
    // load screen does, so a screenshot shows what the window would.
    if get("--screen").as_deref() != Some("boot") || get("--wait").is_some() {
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            feed(&mut model, &live);
            let ScreenVm::Boot(b) = model.view().screen else {
                break;
            };
            if Instant::now() >= end
                || (!b.checks.iter().any(|c| c.state == CheckState::Pending) && b.checks.len() > 4)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // let the first reads of every job land
        std::thread::sleep(Duration::from_millis(300));
        feed(&mut model, &live);
    }
    if get("--screen").as_deref() != Some("boot") {
        model.update(Event::Tick { elapsed_ms: 10_000 });
    }
    if let Some(seq) = get("--keys") {
        let seq = KeySeq::parse(&seq).map_err(|e| e.to_string())?;
        let mut session = None;
        for k in seq.keys() {
            for e in model.update(Event::Key(*k)) {
                match e {
                    Effect::TerminalOpen => session = start_terminal(&mut model, &terminal_cfg),
                    Effect::TerminalKey(k) => {
                        if let Some(s) = session.as_mut() {
                            s.send_key(k);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(s) = &session {
            // let the shell answer, then show what it drew
            std::thread::sleep(Duration::from_secs(3));
            model.update(Event::Terminal(Some(s.screen())));
        }
    }

    let mut renderer = Renderer::new(&device, format);
    let mut shoot = |model: &mut Model, glyphs: &mut Glyphs, path: &str| {
        write_ppm(
            &device,
            &queue,
            &mut renderer,
            model,
            &theme,
            glyphs,
            size,
            scale,
            path,
        )
    };

    if let Some(steps) = get("--tour") {
        // `--tour STEPS --out DIR`: many frames from one run (a UI tour).
        let dir = get("--out").ok_or("--tour needs --out DIR")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(&steps).map_err(|e| format!("{steps}: {e}"))?;
        let steps = parse_tour(&text)?;
        let mut tick = 10_000u64;
        for (i, step) in steps.iter().enumerate() {
            for k in &step.keys {
                model.update(Event::Key(*k));
                // a write goes to the server on the key press: let it land
                feed(&mut model, &live);
            }
            std::thread::sleep(Duration::from_millis(step.wait_ms));
            feed(&mut model, &live);
            tick += 1_000;
            model.update(Event::Tick { elapsed_ms: tick });
            let path = format!("{dir}/{}.ppm", step.name);
            shoot(&mut model, &mut glyphs, &path)?;
            eprintln!("portal: tour step {} {}", i + 1, step.name);
        }
        return Ok(());
    }
    shoot(&mut model, &mut glyphs, &out)
}

/// One step of a tour: some keys, then a frame named after the step.
struct TourStep {
    name: String,
    keys: Vec<flynnos_ui_core::KeyPress>,
    wait_ms: u64,
}

/// The tour file: one step per line, `name: item item ...`. An item is a key
/// (`t`, `enter`, `cmd-k`, `space`, as `KeySeq` reads them), a quoted text that
/// is typed one character at a time (`"hello there"`), or `wait=MS` (how long
/// to let the server and the panels settle before the frame; default 400).
/// Blank lines and `#` lines are skipped.
fn parse_tour(text: &str) -> Result<Vec<TourStep>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |m: &str| format!("tour line {}: {m}", n + 1);
        let (name, rest) = line.split_once(':').ok_or_else(|| err("needs `name:`"))?;
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(err("the name is letters, digits and -"));
        }
        let mut keys = Vec::new();
        let mut wait_ms = 400;
        let mut chars = rest.trim().chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                chars.next();
            } else if c == '"' {
                chars.next();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some(ch) => keys.push(flynnos_ui_core::KeyPress::ch(ch)),
                        None => return Err(err("unterminated quote")),
                    }
                }
            } else {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                if let Some(ms) = word.strip_prefix("wait=") {
                    wait_ms = ms.parse().map_err(|_| err("wait=MS needs a number"))?;
                } else {
                    let k = flynnos_ui_core::KeyPress::parse(&word)
                        .map_err(|e| err(&format!("{word}: {e}")))?;
                    keys.push(k);
                }
            }
        }
        steps.push(TourStep {
            name: name.to_string(),
            keys,
            wait_ms,
        });
    }
    if steps.is_empty() {
        return Err("the tour has no steps".into());
    }
    Ok(steps)
}

/// Draws the model off-screen and writes it as a PPM.
#[allow(clippy::too_many_arguments)]
fn write_ppm(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    model: &mut Model,
    theme: &Theme,
    glyphs: &mut Glyphs,
    size: [u32; 2],
    scale: f32,
    out: &str,
) -> Result<(), String> {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let frame = compose(model, theme, glyphs, size, scale);
    renderer.upload_glyphs(queue, glyphs);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let row = (size[0] * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row) * u64::from(size[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    renderer.draw(device, queue, &mut encoder, &view, size, &frame);
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| e.to_string())?;
    let data = slice.get_mapped_range().map_err(|e| e.to_string())?;
    let mut ppm = format!("P6\n{} {}\n255\n", size[0], size[1]).into_bytes();
    for y in 0..size[1] {
        let start = (y * row) as usize;
        for x in 0..size[0] as usize {
            let p = start + x * 4;
            ppm.extend_from_slice(&data[p..p + 3]);
        }
    }
    std::fs::write(out, ppm).map_err(|e| e.to_string())?;
    eprintln!("portal: wrote {out} ({}x{})", size[0], size[1]);
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "portal: the FlynnOS Mac shell\n\n  portal                       open the window\n  portal --screenshot F.ppm    render one frame off-screen\n         [--size WxH] [--scale N] [--screen boot|main] [--keys \"KEYS\"]\n\n  --config PATH   flynnos.toml to read (default ~/.config/flynnos/flynnos.toml,\n                  or $FLYNNOS_CONFIG); its [connectors.arcade] says how to reach ARCADE"
        );
        return;
    }
    if args.iter().any(|a| a == "--sweep") {
        #[cfg(feature = "sweep")]
        std::process::exit(sweep::run(&args));
        #[cfg(not(feature = "sweep"))]
        {
            eprintln!("portal: --sweep is a CI test tool, not part of this build");
            std::process::exit(2);
        }
    }
    if args.iter().any(|a| a == "--screenshot" || a == "--tour") {
        if let Err(e) = screenshot(&args) {
            eprintln!("portal: {e}");
            std::process::exit(1);
        }
        return;
    }
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("portal: no window system: {e}");
            std::process::exit(1);
        }
    };
    let mut app = App::new(load_live_config(&args));
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("portal: {e}");
        std::process::exit(1);
    }
    if app.failed {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::parse_tour;

    #[test]
    fn a_tour_line_is_keys_text_and_a_wait() {
        let s = parse_tour("# c\n\n01-a: t j \"a b\" cmd-k wait=50\n02-b:\n").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].name, "01-a");
        assert_eq!(s[0].keys.len(), 6);
        assert_eq!(s[0].wait_ms, 50);
        assert!(s[1].keys.is_empty() && s[1].wait_ms == 400);
    }

    #[test]
    fn a_bad_tour_is_refused() {
        assert!(parse_tour("").is_err());
        assert!(parse_tour("no colon").is_err());
        assert!(parse_tour("a: \"open").is_err());
        assert!(parse_tour("a: nonsense-key").is_err());
    }

    #[test]
    fn the_checked_in_tour_parses() {
        let s = parse_tour(include_str!("../tour/ui-tour.txt")).unwrap();
        assert!(s.len() > 20);
    }
}
