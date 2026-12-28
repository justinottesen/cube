//! The window: connection status, the scramble and how far along it the cube
//! is, the timer, the 3D cube, the moves made so far, and the sessions of
//! solves with their statistics.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use cube::analysis::{self, Analysis, Method};
use cube::ble::{self, Control, LinkEvent};
use cube::gan::CubeEvent;
use cube::guide::{Guide, Stage};
use cube::moves::Move;
use cube::penalty::{self, Outcome, Penalty};
use cube::render::scene::pose_to_quat;
use cube::render::{CubeRenderer, Scene};
use cube::scramble::Scramble;
use cube::logbook::Logbook;
use cube::session::Solve;
use cube::solution;
use cube::state::CubeState;
use cube::stats::Average;
use cube::timer::{Phase, format_time};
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
/// Time between frames while something on screen is changing. The window is
/// not held to the monitor's refresh, so that key presses are read the moment
/// they arrive; this stops it drawing thousands of frames a second instead.
const FRAME_TIME: Duration = Duration::from_millis(8);
/// Width of the list of times, and its width while one of them is opened up.
const TIMES_WIDTH: f32 = 310.0;
const TIMES_WIDTH_OPEN: f32 = 370.0;
/// Size of the scramble's letters.
const SCRAMBLE_SIZE: f32 = 21.0;
/// From this long into inspection the countdown is shown as a warning.
/// Judges call out eight seconds, and twelve.
const INSPECTION_WARNING: Duration = Duration::from_secs(8);
/// Scrambles kept ready, so the next one appears the instant a solve ends.
const SCRAMBLES_READY: usize = 2;

const GREEN: egui::Color32 = egui::Color32::from_rgb(60, 190, 90);
const AMBER: egui::Color32 = egui::Color32::from_rgb(230, 170, 40);
const RED: egui::Color32 = egui::Color32::from_rgb(220, 70, 60);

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
    /// Each with the moment it arrived.
    events: mpsc::Receiver<(Instant, LinkEvent)>,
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
                    let delivered = sender.send((Instant::now(), event)).is_ok();
                    // The window sleeps when idle; wake it to show this.
                    context.request_repaint();
                    delivered
                };
                if let Err(error) = runtime.block_on(ble::run(mac, &mut emit, &mut control_queue)) {
                    for_errors.send((Instant::now(), LinkEvent::Ended(Err(format!("Bluetooth is not available: {error}"))))).ok();
                    waker.request_repaint();
                }
                finish.send(()).ok();
            })
            .expect("could not start the Bluetooth thread");
        Self { events, controls, finished }
    }
}

/// Starts the thread that works out scrambles ahead of time. It stops when
/// the window, holding the other end, goes away.
fn scramble_supply(context: egui::Context) -> mpsc::Receiver<Scramble> {
    let (sender, scrambles) = mpsc::sync_channel(SCRAMBLES_READY);
    std::thread::Builder::new()
        .name("scrambles".into())
        .spawn(move || {
            while sender.send(Scramble::random()).is_ok() {
                context.request_repaint();
            }
        })
        .expect("could not start the scramble thread");
    scrambles
}

/// How a penalty is written in front of what earned it.
fn penalty_label(penalty: Option<Penalty>) -> (&'static str, egui::Color32) {
    match penalty {
        Some(Penalty::Dnf) => ("DNF", RED),
        Some(Penalty::PlusTwo) => ("+2", AMBER),
        None => ("Note", AMBER),
    }
}

/// The scramble with the cube's progress along it: turns made are dimmed,
/// turns that take back a wrong one are red, and the one to make now is underlined.
fn guide_text(guide: &Guide, visuals: &egui::Visuals) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::monospace(SCRAMBLE_SIZE);
    let mut awaiting_next = true;
    for step in guide.steps() {
        if !job.is_empty() {
            job.append(" ", 0.0, egui::TextFormat { font_id: font.clone(), ..Default::default() });
        }
        let next = step.stage != Stage::Done && std::mem::take(&mut awaiting_next);
        let color = match step.stage {
            Stage::Done => visuals.weak_text_color(),
            Stage::Undo => RED,
            Stage::Todo if next => visuals.strong_text_color(),
            Stage::Todo => visuals.text_color(),
        };
        let underline = if next { egui::Stroke::new(2.0, color) } else { egui::Stroke::NONE };
        job.append(&step.turn.to_string(), 0.0, egui::TextFormat { font_id: font.clone(), color, underline, ..Default::default() });
    }
    job
}

/// What was asked for in a solve's opened-up entry.
enum DetailsAction {
    /// Delete the solve. Asked once and confirmed once.
    AskToDelete,
    Delete,
    Keep,
}

/// One row of the times list, as coloured text: its number, the time as a
/// link, and the averages of five and of twelve that end with it.
fn times_row(number: usize, solve: &Solve, ao5: Option<Average>, ao12: Option<Average>, open: bool, visuals: &egui::Visuals) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: String, color| {
        job.append(&text, 0.0, egui::TextFormat { font_id: egui::FontId::monospace(13.0), color, ..Default::default() });
    };
    add(format!("{number:>4}. "), visuals.weak_text_color());
    add(format!("{:>9}", solve.outcome()), if open { visuals.strong_text_color() } else { visuals.hyperlink_color });
    for average in [ao5, ao12] {
        match average {
            Some(average) => add(format!("  {average:>8}"), visuals.text_color()),
            None => add(format!("  {:>8}", "-"), visuals.weak_text_color()),
        }
    }
    job
}

/// The opened-up entry of the times list: the time, any penalty and what it
/// was for, the scramble, the solution. `deleting` is whether deleting it
/// has been asked for and awaits a yes.
fn solve_details(ui: &mut egui::Ui, solve: &Solve, deleting: bool) -> Option<DetailsAction> {
    let mut action = None;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mono = |text: String| egui::RichText::new(text).monospace();

        ui.weak("Time");
        let timed = format_time(solve.time);
        ui.label(mono(match solve.outcome() {
            Outcome::Time { added: 0, .. } => timed,
            Outcome::Time { total, added } => format!("{} ({timed} + {added})", format_time(total)),
            Outcome::Dnf => format!("DNF ({timed})"),
        }));
        for problem in &solve.problems {
            let (label, colour) = penalty_label(problem.penalty());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(colour, label);
                ui.label(format!("{problem}."));
            });
        }
        if !solve.after_stop.is_empty() {
            let turns = solution::notation(&solution::simplify(&solve.after_stop));
            ui.weak(format!("Turned in the second after the stop: {turns}"));
        }

        ui.add_space(6.0);
        ui.weak("Scramble");
        match &solve.scramble {
            Some(scramble) => ui.label(mono(scramble.to_string())),
            None => ui.weak("None: the timer was started before one was ready."),
        };

        ui.add_space(6.0);
        ui.weak("Solution");
        if solve.solution.is_empty() {
            ui.weak("No moves were recorded. Was the cube connected?");
        } else {
            let reported = solution::notation(&solution::as_reported(&solve.events));
            ui.label(mono(solution::notation(&solve.solution)))
                .on_hover_text(format!("As the cube reported it, before tidying up:\n{reported}"));
        }
        if solve.lost_moves {
            ui.colored_label(AMBER, "Some moves were lost on the way from the cube, so this is incomplete.");
        }

        ui.add_space(6.0);
        ui.weak("Analysis");
        analysis_tree(ui, solve.analysis());

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if deleting {
                ui.label("Delete this solve for good?");
                if ui.button(egui::RichText::new("Delete").color(RED)).clicked() {
                    action = Some(DetailsAction::Delete);
                }
                if ui.button("Keep").clicked() {
                    action = Some(DetailsAction::Keep);
                }
            } else if ui.small_button("Delete solve").on_hover_text("Take this solve out of the session").clicked() {
                action = Some(DetailsAction::AskToDelete);
            }
        });
    });
    action
}

/// A solve broken down into the stages of its method, as a tree: each stage
/// with how long it took and how many turns, and under the stages that have
/// no smaller parts, the turns themselves.
fn analysis_tree(ui: &mut egui::Ui, analysis: &Analysis) {
    if analysis.method == Method::Unknown {
        ui.horizontal_wrapped(|ui| {
            ui.label(analysis.method.name());
            ui.weak(&analysis.note);
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.label(analysis.method.name());
        ui.weak(&analysis.note);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.weak(stage_columns("time", "turns")));
    });
    for stage in &analysis.phases {
        stage_rows(ui, stage);
    }
}

/// The two figures at the right-hand end of a stage's line, in columns.
fn stage_columns(time: &str, turns: &str) -> egui::RichText {
    egui::RichText::new(format!("{time:>7}{turns:>6}")).monospace()
}

fn stage_rows(ui: &mut egui::Ui, stage: &analysis::Phase) {
    let line = |ui: &mut egui::Ui| {
        ui.label(&stage.name);
        if let Some(detail) = &stage.detail {
            ui.weak(detail);
        }
        if stage.status == analysis::Status::Unfinished {
            ui.colored_label(AMBER, "not finished");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match stage.status {
            analysis::Status::Skipped => ui.weak("skipped"),
            analysis::Status::Done | analysis::Status::Unfinished => {
                // No count where there is nothing to count: waiting, or reaching for the timer.
                let turns = if stage.steps.is_empty() { "-".to_owned() } else { stage.turns().to_string() };
                ui.label(stage_columns(&format_time(stage.time()), &turns))
            }
        });
    };
    // A stage with parts folds away; one without starts where the name of
    // one that folds does, past the arrow.
    let indent = ui.spacing().indent;
    if !stage.parts.is_empty() {
        let id = ui.make_persistent_id(("stage", &stage.name));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, line)
            .body(|ui| stage.parts.iter().for_each(|part| stage_rows(ui, part)));
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(indent);
        line(ui);
    });
    if !stage.steps.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| ui.label(egui::RichText::new(solution::notation(&stage.steps)).font(egui::FontId::monospace(11.0)).weak()));
        });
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

    /// The sessions of solves, and in `book.session` the timer, the
    /// scramble, inspection and the solves of the session on show:
    /// everything about the attempts themselves.
    book: Logbook,
    scrambles: mpsc::Receiver<Scramble>,
    /// The solve in the list whose details are open.
    expanded: Option<usize>,
    /// Deleting that solve has been asked for and awaits a yes.
    deleting: bool,
    /// The height of one row of the times list with the gap below it, and of
    /// the opened-up details, as they came out the last time they were drawn.
    row_pitch: f32,
    details_height: f32,
    /// The new name being typed for the session on show, and whether the
    /// box for it still has to be given the keyboard.
    renaming: Option<String>,
    rename_wants_focus: bool,
    /// A reading of the cube link's clock and the moment it was taken, for
    /// placing the cube's events on the timer's clock.
    link_clock: Option<(Duration, Instant)>,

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
            book: Logbook::open(options.data),
            scrambles: scramble_supply(context.egui_ctx.clone()),
            expanded: None,
            deleting: false,
            // A first guess, put right by the first frame.
            row_pitch: 19.0,
            details_height: 300.0,
            renaming: None,
            rename_wants_focus: false,
            link_clock: None,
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

    fn show_session(&mut self, index: usize) {
        if self.book.show_session(index) {
            (self.expanded, self.deleting) = (None, false);
        }
    }

    fn delete_solve(&mut self, index: usize) {
        if self.book.delete_solve(index) {
            (self.expanded, self.deleting) = (None, false);
        }
    }


    fn handle(&mut self, event: LinkEvent, arrived: Instant) {
        match event {
            LinkEvent::Searching => {
                if !matches!(self.status, Status::Failed(_)) {
                    self.status = Status::Searching;
                }
                self.cube_gone();
            }
            LinkEvent::Connecting { name, .. } => self.status = Status::Connecting(name),
            LinkEvent::Ended(Ok(_)) => self.cube_gone(),
            LinkEvent::Ended(Err(error)) => {
                self.cube_gone();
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
                self.handle_cube(event, arrived);
            }
        }
    }

    fn cube_gone(&mut self) {
        self.battery = None;
        // The next connection keeps its own clock.
        self.link_clock = None;
        self.book.session.cube_gone();
    }

    fn handle_cube(&mut self, event: CubeEvent, arrived: Instant) {
        match event {
            CubeEvent::Synced { state } | CubeEvent::Resynced { state } => {
                self.display.reset(state);
                self.solved = state.is_solved();
                self.book.session.cube_synced(state, arrived);
            }
            CubeEvent::Move(event) => {
                // The drawing works in the cube's own terms; the strip and the solution, the solver's.
                self.display.waiting.push_back(event.mv);
                self.remember(event.seen().to_string());
                self.solved = event.state.is_solved();
                let at = self.happened(event.host, arrived);
                self.book.session.cube_turned(event.mv, event.state, event.orientation, at);
            }
            CubeEvent::Rotation(event) => {
                self.remember(event.rotation.to_string());
                let at = self.happened(event.host, arrived);
                self.book.session.cube_rotated(event.rotation, event.orientation, at);
            }
            CubeEvent::Gyro { host, pose, .. } => {
                // Gyro readings are passed on the moment they come in, many
                // times a second, which makes them the ones to set the clock by.
                self.link_clock = Some((host, arrived));
                if let Some(pose) = pose {
                    self.display.pose = pose_to_quat(pose);
                }
            }
            CubeEvent::OrientationHome => self.book.session.cube_home(),
            CubeEvent::Battery(level) => self.battery = Some(level),
            CubeEvent::Hardware(_) => {}
        }
    }

    /// When something the cube reported happened, on the timer's clock.
    /// `host` is its time on the cube link's clock, which is truer than
    /// `arrived` for a move that was held back or recovered.
    fn happened(&self, host: Duration, arrived: Instant) -> Instant {
        let happened = match self.link_clock {
            Some((clock, read)) if host >= clock => read + (host - clock),
            Some((clock, read)) => read.checked_sub(clock - host).unwrap_or(read),
            None => arrived,
        };
        happened.min(arrived)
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

    /// Reads the keyboard. Runs first thing each frame, so that the times
    /// taken here are as close as possible to when the keys really moved.
    fn handle_keys(&mut self, ui: &egui::Ui, now: Instant) {
        if self.renaming.is_some() {
            // The keyboard is busy typing a name. It can only come to this with the timer idle.
            return;
        }
        // Nothing here takes typed text, and a button holding the keyboard
        // focus would be pressed by Space, the timer's key.
        ui.ctx().memory_mut(|memory| {
            if let Some(widget) = memory.focused() {
                memory.surrender_focus(widget);
            }
        });
        let (events, focused) = ui.input(|input| (input.events.clone(), input.focused));
        for event in events {
            match event {
                egui::Event::Key { key, pressed: true, repeat: false, .. } => self.key_down(key, now),
                egui::Event::Key { key: egui::Key::Space, pressed: false, .. } => {
                    if self.book.session.start_key_up(now) {
                        // From here on the strip holds the solve, not the scrambling.
                        self.history.clear();
                    }
                }
                egui::Event::WindowFocused(false) => self.book.session.cancel_hold(),
                _ => {}
            }
        }
        if !focused {
            // The release of a held key would go to some other window.
            self.book.session.cancel_hold();
        }
    }

    fn key_down(&mut self, key: egui::Key, now: Instant) {
        let idle = self.book.session.phase(now) == Phase::Idle;
        if self.book.session.key_down(key == egui::Key::Space, now, SystemTime::now()) {
            // That key stopped the timer, and means nothing else.
            return;
        }
        match key {
            egui::Key::Escape => self.book.session.cancel_hold(),
            egui::Key::H if idle => self.set_home(),
            egui::Key::N if idle => self.book.session.skip_scramble(),
            _ => {}
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, idle: bool) {
        ui.horizontal(|ui| {
            let (colour, text) = match &self.status {
                Status::Searching => (AMBER, "Looking for a cube - turn a face to wake it".to_owned()),
                Status::Connecting(name) => (AMBER, format!("Connecting to {name}")),
                Status::Connected(name) => (GREEN, format!("Connected to {name}")),
                Status::Failed(error) => (RED, error.clone()),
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
                let connected = matches!(self.status, Status::Connected(_));
                let button = ui.add_enabled(connected && idle, egui::Button::new("Set home"));
                let hint = "Hold the cube white on top and green towards you, then press this (or H). \
                            The cube cannot tell where you are sitting, so this is how it learns which side is the front.";
                if button.on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                    self.set_home();
                }
                let button = ui.add_enabled(idle && self.book.session.scramble().is_some(), egui::Button::new("New scramble"));
                let hint = "Skip this scramble and show another (or N). \
                            The cube does not have to be solved first: the turns shown lead to the scramble from wherever it is.";
                if button.on_hover_text(hint).clicked() {
                    self.book.session.skip_scramble();
                }
            });
        });
    }

    fn scramble_panel(&mut self, ui: &mut egui::Ui) {
        let plain = |text: String| egui::RichText::new(text).monospace().size(SCRAMBLE_SIZE);
        ui.vertical_centered(|ui| match (self.book.session.guide(), self.book.session.scramble()) {
            (Some(guide), _) => {
                ui.label(guide_text(guide, ui.visuals()));
            }
            // No cube to follow, or a solve under way.
            (None, Some(scramble)) => {
                ui.label(plain(scramble.to_string()).strong());
            }
            (None, None) => {
                ui.label(plain("Scrambling...".to_owned()).weak());
            }
        });
    }

    fn timer_display(&mut self, ui: &mut egui::Ui, now: Instant) {
        let phase = self.book.session.phase(now);
        let inspection = self.book.session.inspection(now);
        let last = self.book.session.solves().last();
        let plain = ui.visuals().strong_text_color();
        let (text, colour) = match (phase, inspection) {
            (Phase::Running, _) => (format_time(self.book.session.timer().shown(now)), plain),
            // The countdown, which goes on while the start key is held.
            (_, Some(elapsed)) => {
                let colour = match elapsed {
                    _ if elapsed > penalty::INSPECTION => RED,
                    _ if elapsed >= INSPECTION_WARNING => AMBER,
                    _ => plain,
                };
                (penalty::inspection_readout(elapsed), colour)
            }
            (Phase::Idle, None) => (last.map_or("0.00".to_owned(), |solve| solve.outcome().to_string()), plain),
            (Phase::Holding | Phase::Armed, None) => ("0.00".to_owned(), plain),
        };
        let colour = match phase {
            Phase::Holding => RED,
            Phase::Armed => GREEN,
            Phase::Idle | Phase::Running => colour,
        };
        let hint = match (phase, inspection.is_some()) {
            (Phase::Running, _) => "Any key stops",
            (Phase::Holding, _) => "Keep holding",
            (Phase::Armed, _) => "Let go to start",
            (Phase::Idle, true) => "Inspection - hold Space, then let go to start",
            (Phase::Idle, false) if self.book.session.guide().is_some() => "Scramble the cube: inspection starts when it is done",
            (Phase::Idle, false) => "Hold Space, then let go to start",
        };
        ui.vertical_centered(|ui| {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(text).monospace().size(84.0).color(colour));
            ui.weak(hint);
            // Why the time just shown is not simply the time.
            if let (Phase::Idle, None, Some(solve)) = (phase, inspection, last) {
                for problem in &solve.problems {
                    let (label, colour) = penalty_label(problem.penalty());
                    ui.colored_label(colour, format!("{label}: {problem}"));
                }
            }
        });
    }

    /// Which session is on show, with the means to change, add and rename.
    fn session_picker(&mut self, ui: &mut egui::Ui, idle: bool) {
        if let Some(name) = &mut self.renaming {
            let done = ui.horizontal(|ui| {
                let hint = "Enter to keep the name, Escape to leave it as it was";
                let box_ = ui.add(egui::TextEdit::singleline(name).desired_width(ui.available_width() - 8.0)).on_hover_text(hint);
                if std::mem::take(&mut self.rename_wants_focus) {
                    box_.request_focus();
                }
                // Losing the keyboard ends it; Enter is the way that keeps the name.
                box_.lost_focus().then(|| ui.input(|input| input.key_pressed(egui::Key::Enter)))
            });
            if let Some(keep) = done.inner {
                let name = self.renaming.take().unwrap_or_default();
                if keep {
                    self.book.rename_session(&name);
                }
            }
            return;
        }
        let Some(name) = self.book.sessions().get(self.book.current()).map(|session| session.name.clone()) else {
            ui.strong("Times");
            return;
        };
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(idle, |ui| {
                egui::ComboBox::from_id_salt("session").selected_text(&name).width(150.0).show_ui(ui, |ui| {
                    for (index, session) in self.book.sessions().iter().enumerate() {
                        if ui.selectable_label(index == self.book.current(), &session.name).clicked() {
                            chosen = Some(index);
                        }
                    }
                });
                if ui.button("New").on_hover_text("Start a new, empty session").clicked() && self.book.new_session() {
                    (self.expanded, self.deleting) = (None, false);
                }
                if ui.button("Rename").clicked() {
                    (self.renaming, self.rename_wants_focus) = (Some(name.clone()), true);
                }
            });
        });
        if let Some(index) = chosen.filter(|&index| index != self.book.current()) {
            self.show_session(index);
        }
    }

    /// The session's figures: its best single, its best averages, its mean.
    fn stats_block(&self, ui: &mut egui::Ui) {
        let time = |time: Option<Duration>| egui::RichText::new(time.map_or("-".to_owned(), format_time)).monospace();
        let (stats, solves) = (self.book.stats(), self.book.session.solves().len());
        egui::Grid::new("stats").num_columns(3).spacing([14.0, 3.0]).show(ui, |ui| {
            for (name, value) in [("Best", stats.best), ("Best ao5", stats.best_ao5), ("Best ao12", stats.best_ao12)] {
                ui.weak(name);
                ui.label(time(value));
                ui.end_row();
            }
            ui.weak("Average");
            ui.label(time(stats.mean));
            // The mean has no place for a DNF, so say how many solves it speaks for.
            ui.weak(match (stats.counted, solves) {
                (_, 0) => "no solves yet".to_owned(),
                (1, 1) => "of 1 solve".to_owned(),
                (counted, solves) if counted == solves => format!("of {solves} solves"),
                (counted, solves) => format!("of {counted}; {} DNF", solves - counted),
            });
            ui.end_row();
        });
    }

    fn times_list(&mut self, ui: &mut egui::Ui, idle: bool) {
        ui.add_space(4.0);
        self.session_picker(ui, idle);
        if let Some(error) = self.book.error() {
            ui.colored_label(RED, format!("Solves are not being saved: {error}"));
        }
        ui.add_space(4.0);
        self.stats_block(ui);
        ui.separator();
        ui.label(egui::RichText::new(format!("{:>5} {:>9}  {:>8}  {:>8}", "", "time", "ao5", "ao12")).monospace().weak());

        // Only the rows in view are laid out: a session can run to thousands
        // of solves, and all of them every frame would slow the timer down.
        // That takes knowing where each row is without laying it out, which
        // goes by the heights measured the frame before.
        let (solves, stats) = (self.book.session.solves(), self.book.stats());
        let (pitch, details) = (self.row_pitch, self.details_height);
        // Places count down the list: the newest solve is at place 0.
        let open_place = self.expanded.filter(|&index| index < solves.len()).map(|index| solves.len() - 1 - index);
        let top_of = |place: usize| place as f32 * pitch + if open_place.is_some_and(|open| place > open) { details } else { 0.0 };
        let (mut clicked, mut action, mut measured) = (None, None, (pitch, details));
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, viewport| {
            ui.set_height(top_of(solves.len()));
            let first = match open_place {
                // Scrolled into the open solve's details: start from its row, so they are drawn.
                Some(open) if viewport.min.y >= top_of(open) && viewport.min.y < top_of(open + 1) => open,
                Some(open) if viewport.min.y >= top_of(open + 1) => ((viewport.min.y - details) / pitch) as usize,
                _ => (viewport.min.y.max(0.0) / pitch) as usize,
            };
            let first = first.min(solves.len());
            let visible = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.max_rect().top() + top_of(first)..=ui.max_rect().bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(visible), |ui| {
                // So that each row is the same widget to egui wherever the list is scrolled to.
                ui.skip_ahead_auto_ids(first);
                for place in first..solves.len() {
                    if top_of(place) > viewport.max.y {
                        break;
                    }
                    let index = solves.len() - 1 - place;
                    let (solve, open) = (&solves[index], open_place == Some(place));
                    let average = |averages: &[Option<Average>]| averages.get(index).copied().flatten();
                    let row = times_row(index + 1, solve, average(&stats.ao5), average(&stats.ao12), open, ui.visuals());
                    let hint = if open { "Hide the scramble, solution and analysis" } else { "Show the scramble, solution and analysis" };
                    let row_top = ui.cursor().top();
                    let row = ui.add(egui::Label::new(row).selectable(false).sense(egui::Sense::click()));
                    if row.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked() {
                        clicked = Some(index);
                    }
                    measured.0 = ui.cursor().top() - row_top;
                    if open {
                        let details_top = ui.cursor().top();
                        action = solve_details(ui, solve, self.deleting).map(|action| (index, action));
                        ui.add_space(4.0);
                        measured.1 = ui.cursor().top() - details_top;
                    }
                }
            });
        });
        (self.row_pitch, self.details_height) = measured;
        if let Some(index) = clicked {
            (self.expanded, self.deleting) = ((self.expanded != Some(index)).then_some(index), false);
        }
        match action {
            Some((_, DetailsAction::AskToDelete)) => self.deleting = true,
            Some((_, DetailsAction::Keep)) => self.deleting = false,
            Some((index, DetailsAction::Delete)) => self.delete_solve(index),
            None => {}
        }
    }

    fn times_width(&self) -> f32 {
        // Wide enough to read a scramble and a solution while one is open.
        if self.expanded.is_some() { TIMES_WIDTH_OPEN } else { TIMES_WIDTH }
    }

    fn history_strip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.solved {
                ui.colored_label(GREEN, "Solved");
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
        context.request_repaint_after(Duration::from_millis(50));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok((arrived, event)) = self.link.events.try_recv() {
            self.handle(event, arrived);
        }
        let now = Instant::now();
        self.handle_keys(ui, now);
        self.book.save_changes();
        if self.book.session.scramble().is_none()
            && let Ok(scramble) = self.scrambles.try_recv()
        {
            self.book.session.give_scramble(scramble, now);
        }

        let elapsed = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        let phase = self.book.session.phase(now);
        if self.display.advance(elapsed) || phase == Phase::Running {
            ui.ctx().request_repaint_after(FRAME_TIME);
        } else if let Some(arms_at) = self.book.session.timer().arms_at(now) {
            // Nothing else will wake the window to turn the timer green.
            ui.ctx().request_repaint_after(arms_at.saturating_duration_since(now));
        }
        if self.book.session.inspection(now).is_some_and(|elapsed| elapsed <= penalty::INSPECTION_LIMIT) {
            // The countdown changes once a second, and must not be late doing it.
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }

        egui::Panel::top("status").show(ui, |ui| {
            ui.add_space(4.0);
            self.status_bar(ui, phase == Phase::Idle);
            ui.add_space(4.0);
        });
        egui::Panel::top("scramble").show(ui, |ui| {
            ui.add_space(10.0);
            self.scramble_panel(ui);
            ui.add_space(10.0);
        });
        egui::Panel::right("times")
            .resizable(false)
            .exact_size(self.times_width())
            .show(ui, |ui| self.times_list(ui, phase == Phase::Idle));
        egui::Panel::bottom("history").show(ui, |ui| {
            ui.add_space(6.0);
            self.history_strip(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            self.timer_display(ui, now);
            self.cube_view(ui);
        });

        self.take_screenshot(&ui.ctx().clone());
    }

    fn on_exit(&mut self) {
        // Let go of the cube, so it is free for the next connection. Do not hang if that stalls.
        self.link.controls.send(Control::Shutdown).ok();
        self.link.finished.recv_timeout(Duration::from_secs(2)).ok();
    }
}
