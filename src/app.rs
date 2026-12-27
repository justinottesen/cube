//! The window: connection status, the 3D cube, and the moves made so far.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cube::ble::{self, Control, LinkEvent};
use cube::gan::CubeEvent;
use cube::moves::Move;
use cube::render::scene::pose_to_quat;
use cube::render::{CubeRenderer, Scene};
use cube::state::CubeState;
use eframe::egui_wgpu::{self, wgpu};
use eframe::egui;
use tokio::sync::mpsc as async_mpsc;

use crate::Options;

/// How long one quarter turn takes on screen when nothing is waiting behind it.
const TURN_TIME: f32 = 0.11;
/// With more than this many turns waiting, the older ones are shown at once:
/// the picture must not fall behind the cube.
const MAX_WAITING: usize = 6;
/// Time constant for easing the drawn orientation towards the latest gyro
/// reading. The cube reports its orientation only 10 to 25 times a second.
const POSE_SMOOTHING: f32 = 0.05;
/// How long `--screenshot` waits before taking the picture.
const SCREENSHOT_AFTER: Duration = Duration::from_secs(8);
/// Moves and rotations kept for the strip along the bottom.
const HISTORY: usize = 400;

/// The cube as drawn, which trails the real one by the turns still animating.
struct Display {
    /// The state on screen, not counting the turn in progress.
    state: CubeState,
    /// Turns the cube has made that are not on screen yet; the first is in progress.
    waiting: VecDeque<Move>,
    progress: f32,
    /// The orientation on screen, and the one it is easing towards.
    shown_pose: glam::Quat,
    pose: glam::Quat,
}

impl Display {
    fn new() -> Self {
        Self {
            state: CubeState::SOLVED,
            waiting: VecDeque::new(),
            progress: 0.0,
            shown_pose: glam::Quat::IDENTITY,
            pose: glam::Quat::IDENTITY,
        }
    }

    /// Starts again from a state the cube reported.
    fn reset(&mut self, state: CubeState) {
        self.state = state;
        self.waiting.clear();
        self.progress = 0.0;
    }

    /// Moves the animation on by `seconds`. Returns whether anything is still moving.
    fn advance(&mut self, seconds: f32) -> bool {
        while self.waiting.len() > MAX_WAITING {
            self.finish_turn();
        }
        if !self.waiting.is_empty() {
            // The more turns are waiting, the faster each one plays.
            self.progress += seconds / TURN_TIME * self.waiting.len() as f32;
            while self.progress >= 1.0 && !self.waiting.is_empty() {
                self.finish_turn();
                self.progress -= 1.0;
            }
            if self.waiting.is_empty() {
                self.progress = 0.0;
            }
        }
        let blend = 1.0 - (-seconds / POSE_SMOOTHING).exp();
        self.shown_pose = self.shown_pose.slerp(self.pose, blend).normalize();
        !self.waiting.is_empty() || self.shown_pose.angle_between(self.pose) > 0.002
    }

    fn finish_turn(&mut self) {
        if let Some(mv) = self.waiting.pop_front() {
            self.state.apply(mv);
        }
    }

    fn scene(&self) -> Scene {
        // Ease in and out, so a turn starts and stops like a hand does it.
        let eased = self.progress * self.progress * (3.0 - 2.0 * self.progress);
        let [x, y, z, w] = self.shown_pose.to_array();
        Scene {
            state: self.state,
            turning: self.waiting.front().map(|&mv| (mv, eased)),
            // Back from drawing axes to the tracker's, which `Scene` expects.
            pose: [x, -z, y, w],
        }
    }
}

enum Status {
    Searching,
    Connecting(String),
    Connected(String),
    /// Bluetooth itself is unusable; nothing more will happen.
    Failed(String),
}

/// The background thread that talks to the cube.
struct Link {
    events: mpsc::Receiver<LinkEvent>,
    controls: async_mpsc::UnboundedSender<Control>,
    finished: mpsc::Receiver<()>,
}

impl Link {
    fn start(context: egui::Context, mac: Option<[u8; 6]>) -> Self {
        let (sender, events) = mpsc::channel();
        let (controls, mut control_queue) = async_mpsc::unbounded_channel();
        let (finish, finished) = mpsc::channel();
        std::thread::Builder::new()
            .name("cube-link".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                let (for_errors, waker) = (sender.clone(), context.clone());
                let mut emit = move |event| {
                    let delivered = sender.send(event).is_ok();
                    // The window sleeps when idle; wake it to show this.
                    context.request_repaint();
                    delivered
                };
                if let Err(error) = runtime.block_on(ble::run(mac, &mut emit, &mut control_queue)) {
                    for_errors.send(LinkEvent::Ended(Err(format!("Bluetooth is not available: {error}")))).ok();
                    waker.request_repaint();
                }
                finish.send(()).ok();
            })
            .expect("could not start the Bluetooth thread");
        Self { events, controls, finished }
    }
}

pub struct App {
    link: Link,
    status: Status,
    last_error: Option<String>,
    battery: Option<u8>,
    display: Display,
    /// Moves and rotations as the solver would write them, oldest first.
    history: VecDeque<String>,
    solved: bool,

    gpu: egui_wgpu::RenderState,
    renderer: CubeRenderer,
    texture: Option<egui::TextureId>,
    last_frame: Instant,

    screenshot: Option<PathBuf>,
    screenshot_done: Arc<AtomicBool>,
    screenshot_requested: bool,
    started: Instant,
}

impl App {
    pub fn new(context: &eframe::CreationContext<'_>, options: Options) -> Result<Self, String> {
        let gpu = context.wgpu_render_state.clone().ok_or("this build needs the wgpu renderer")?;
        Ok(Self {
            link: Link::start(context.egui_ctx.clone(), options.mac),
            status: Status::Searching,
            last_error: None,
            battery: None,
            display: Display::new(),
            history: VecDeque::new(),
            solved: true,
            renderer: CubeRenderer::new(&gpu.device),
            gpu,
            texture: None,
            last_frame: Instant::now(),
            screenshot: options.screenshot,
            screenshot_done: Arc::new(AtomicBool::new(false)),
            screenshot_requested: false,
            started: Instant::now(),
        })
    }

    fn handle(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Searching => {
                if !matches!(self.status, Status::Failed(_)) {
                    self.status = Status::Searching;
                }
            }
            LinkEvent::Connecting { name, .. } => self.status = Status::Connecting(name),
            LinkEvent::Ended(Ok(_)) => self.battery = None,
            LinkEvent::Ended(Err(error)) => {
                if error.starts_with("Bluetooth is not available") {
                    self.status = Status::Failed(error);
                } else {
                    self.last_error = Some(error);
                }
            }
            LinkEvent::Cube(event) => {
                if let Status::Connecting(name) = &self.status {
                    self.status = Status::Connected(name.clone());
                    self.last_error = None;
                }
                self.handle_cube(event);
            }
        }
    }

    fn handle_cube(&mut self, event: CubeEvent) {
        match event {
            CubeEvent::Synced { state } | CubeEvent::Resynced { state } => {
                self.display.reset(state);
                self.solved = state.is_solved();
            }
            CubeEvent::Move(event) => {
                // The drawing works in the cube's own terms; the strip shows the solver's.
                self.display.waiting.push_back(event.mv);
                self.remember(event.seen().to_string());
                self.solved = event.state.is_solved();
            }
            CubeEvent::Rotation(event) => self.remember(event.rotation.to_string()),
            CubeEvent::Gyro { pose: Some(pose), .. } => self.display.pose = pose_to_quat(pose),
            CubeEvent::Battery(level) => self.battery = Some(level),
            CubeEvent::Gyro { pose: None, .. } | CubeEvent::OrientationHome | CubeEvent::Hardware(_) => {}
        }
    }

    fn remember(&mut self, entry: String) {
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(entry);
    }

    fn set_home(&mut self) {
        self.link.controls.send(Control::SetHome).ok();
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (colour, text) = match &self.status {
                Status::Searching => (egui::Color32::from_rgb(230, 170, 40), "Looking for a cube - turn a face to wake it".to_owned()),
                Status::Connecting(name) => (egui::Color32::from_rgb(230, 170, 40), format!("Connecting to {name}")),
                Status::Connected(name) => (egui::Color32::from_rgb(60, 190, 90), format!("Connected to {name}")),
                Status::Failed(error) => (egui::Color32::from_rgb(220, 70, 60), error.clone()),
            };
            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 5.0, colour);
            ui.label(text);
            if let Some(level) = self.battery {
                ui.weak(format!("battery {level}%"));
            }
            if let (Some(error), false) = (&self.last_error, matches!(self.status, Status::Connected(_))) {
                ui.weak(format!("(last attempt: {error})"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = ui.add_enabled(matches!(self.status, Status::Connected(_)), egui::Button::new("Set home"));
                let hint = "Hold the cube white on top and green towards you, then press this (or Space). \
                            The cube cannot tell where you are sitting, so this is how it learns which side is the front.";
                if button.on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                    self.set_home();
                }
            });
        });
    }

    fn history_strip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.solved {
                ui.colored_label(egui::Color32::from_rgb(60, 190, 90), "Solved");
            } else {
                ui.weak("Scrambled");
            }
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!self.history.is_empty(), egui::Button::new("Clear")).clicked() {
                    self.history.clear();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // Newest on the right, and kept in view as the strip fills up.
                    egui::ScrollArea::horizontal().stick_to_right(true).show(ui, |ui| {
                        let moves = self.history.iter().map(String::as_str).collect::<Vec<_>>().join(" ");
                        ui.add(egui::Label::new(egui::RichText::new(moves).monospace().size(16.0)).extend());
                    });
                });
            });
        });
    }

    fn cube_view(&mut self, ui: &mut egui::Ui) {
        let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let pixels = (area.size() * ui.ctx().pixels_per_point()).round();
        let (image, replaced) =
            self.renderer.render(&self.gpu.device, &self.gpu.queue, &self.display.scene(), [pixels.x as u32, pixels.y as u32]);

        // Hand the image to egui as a texture; again whenever resizing made a new one.
        let mut textures = self.gpu.renderer.write();
        let texture = match self.texture {
            Some(texture) => {
                if replaced {
                    textures.update_egui_texture_from_wgpu_texture(&self.gpu.device, image, wgpu::FilterMode::Linear, texture);
                }
                texture
            }
            None => *self.texture.insert(textures.register_native_texture(&self.gpu.device, image, wgpu::FilterMode::Linear)),
        };
        let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(texture, area, whole, egui::Color32::WHITE);
    }

    /// For `--screenshot`: give the cube time to connect, then save a picture and quit.
    fn take_screenshot(&mut self, context: &egui::Context) {
        let Some(path) = &self.screenshot else {
            return;
        };
        if self.screenshot_done.load(Ordering::Relaxed) {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.screenshot_requested && self.started.elapsed() > SCREENSHOT_AFTER {
            self.screenshot_requested = true;
            let (path, done, waker) = (path.clone(), self.screenshot_done.clone(), context.clone());
            context.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                let [width, height] = image.resolution().map(|side| side as u32);
                let saved = std::fs::File::create(&path).map_err(|e| e.to_string()).and_then(|file| {
                    let mut encoder = png::Encoder::new(file, width, height);
                    encoder.set_color(png::ColorType::Rgba);
                    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
                    writer.write_image_data(image.as_raw()).map_err(|e| e.to_string())
                });
                match saved {
                    Ok(()) => println!("saved {}", path.display()),
                    Err(error) => eprintln!("could not save {}: {error}", path.display()),
                }
                done.store(true, Ordering::Relaxed);
                waker.request_repaint();
            })));
        }
        context.request_repaint();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.link.events.try_recv() {
            self.handle(event);
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        if self.display.advance(elapsed) {
            ui.ctx().request_repaint();
        }
        if ui.input(|input| input.key_pressed(egui::Key::Space)) {
            self.set_home();
        }

        egui::Panel::top("status").show(ui, |ui| {
            ui.add_space(4.0);
            self.status_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("history").show(ui, |ui| {
            ui.add_space(6.0);
            self.history_strip(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ui, |ui| self.cube_view(ui));

        self.take_screenshot(&ui.ctx().clone());
    }

    fn on_exit(&mut self) {
        // Let go of the cube, so it is free for the next connection. Do not hang if that stalls.
        self.link.controls.send(Control::Shutdown).ok();
        self.link.finished.recv_timeout(Duration::from_secs(2)).ok();
    }
}
