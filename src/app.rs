//! The window: connection status, the scramble and how far along it the cube
//! is, the session's times down the left, and in the middle the timer and
//! the cube as it is turned and held.
//!
//! Picking a solve from the list opens its details down the right, and the
//! middle becomes a replay of it: the cube making the solution's steps, a
//! bar marked with the stages of the solve, and the means to play it, step
//! through it and move about in it.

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
use cube::render::scene::{Turning, pose_to_quat};
use cube::render::{CubeRenderer, Scene};
use cube::replay::Replay;
use cube::scramble::Scramble;
use cube::logbook::Logbook;
use cube::session::Solve;
use cube::solution::{self, Step};
use cube::state::CubeState;
use cube::stats::Average;
use cube::timer::{Phase, format_time};
use eframe::egui_wgpu::{self, wgpu};
use eframe::egui;
use tokio::sync::mpsc as async_mpsc;

use crate::Options;
use crate::algorithms::{Algorithms, Open};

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
/// Time between frames while something on screen is changing. The window is
/// not held to the monitor's refresh, so that key presses are read the moment
/// they arrive; this stops it drawing thousands of frames a second instead.
const FRAME_TIME: Duration = Duration::from_millis(8);
/// Width of the list of times down the left, and of a solve's details down the right.
const TIMES_WIDTH: f32 = 310.0;
const DETAILS_WIDTH: f32 = 400.0;
/// Size of the timer's digits, room allowing.
const CLOCK_SIZE: f32 = 84.0;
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
            stickers: self.state.stickers(),
            turning: self.waiting.front().map(|&mv| Turning::of_move(mv, eased)),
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

/// What was asked for in a solve's details.
enum DetailsAction {
    /// Delete the solve. Asked once and confirmed once.
    AskToDelete,
    Delete,
    Keep,
    /// Put the replay somewhere else.
    Show(Seek),
    /// Put the details away.
    Close,
}

/// A place in a solve to put its replay.
#[derive(Clone, Copy)]
enum Seek {
    /// Where this step of the solution is about to be made.
    Step(usize),
    Time(Duration),
}

/// Where the replay of the solve on show stands, for marking it in the details.
#[derive(Clone, Copy)]
struct Shown {
    /// The clock. `None` if the solve has no replay, and so nothing to click through to.
    at: Option<Duration>,
    /// The step being made or about to be.
    next: Option<usize>,
}

/// The size for the timer's digits that lets `letters` of them fit across.
fn clock_size(ui: &egui::Ui, letters: usize) -> f32 {
    // A monospace letter is about six tenths as wide as it is tall.
    (ui.available_width() / (letters.max(4) as f32 * 0.62)).clamp(24.0, CLOCK_SIZE)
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

/// A solve's details: the time, any penalty and what it was for, the
/// scramble, the solution and the analysis. With a replay, each step and
/// each stage is a link to its place in it. `deleting` is whether deleting
/// the solve has been asked for and awaits a yes.
fn solve_details(ui: &mut egui::Ui, solve: &Solve, deleting: bool, replay: Option<&Replay>) -> Option<DetailsAction> {
    let mut action = None;
    let mono = |text: String| egui::RichText::new(text).monospace();
    let shown = Shown { at: replay.map(Replay::position), next: replay.and_then(Replay::next_step) };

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
        ui.weak(format!("Turned right after the stop: {turns}"));
    }

    ui.add_space(6.0);
    ui.weak("Scramble");
    match &solve.scramble {
        Some(scramble) => ui.label(mono(scramble.to_string())),
        None => ui.weak("None: the timer was started before one was ready."),
    };

    ui.add_space(6.0);
    let title = ui.weak("Solution");
    if solve.solution.is_empty() {
        ui.weak("No moves were recorded. Was the cube connected?");
    } else {
        let reported = solution::notation(&solution::as_reported(&solve.events));
        title.on_hover_text(format!("As the cube reported it, before tidying up:\n{reported}"));
        if let Some(step) = step_links(ui, &solve.solution, 0, shown, 13.0, false) {
            action = Some(DetailsAction::Show(Seek::Step(step)));
        }
    }
    if solve.lost_moves {
        ui.colored_label(AMBER, "Some moves were lost on the way from the cube, so this is incomplete.");
    }

    ui.add_space(6.0);
    ui.weak("Analysis");
    if let Some(seek) = analysis_tree(ui, solve, shown) {
        action = Some(DetailsAction::Show(seek));
    }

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
    action
}

/// Steps as a line of notation that wraps. With a replay, each is a link to
/// its place in it, and the one the replay is at stands out. `first` is
/// where in the solution these steps begin. Returns the step clicked.
fn step_links(ui: &mut egui::Ui, steps: &[Step], first: usize, shown: Shown, size: f32, weak: bool) -> Option<usize> {
    let font = egui::FontId::monospace(size);
    let tone = |text: egui::RichText| if weak { text.weak() } else { text };
    if shown.at.is_none() {
        ui.label(tone(egui::RichText::new(solution::notation(steps)).font(font)));
        return None;
    }
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(size * 0.55, 2.0);
        for (offset, step) in steps.iter().enumerate() {
            let index = first + offset;
            let text = egui::RichText::new(step.to_string()).font(font.clone());
            let text = if shown.next == Some(index) {
                text.color(ui.visuals().strong_text_color()).background_color(ui.visuals().selection.bg_fill)
            } else {
                tone(text)
            };
            let link = ui.add(egui::Label::new(text).selectable(false).sense(egui::Sense::click()));
            if link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                clicked = Some(index);
            }
        }
    });
    clicked
}

/// A solve broken down into the stages of its method, as a tree: each stage
/// with how long it took, how many turns and how many turns a second, and
/// under the stages that have no smaller parts, the turns themselves. Then
/// the same figures for the whole solve. Returns where in the replay was
/// asked for, by clicking a stage or a turn.
fn analysis_tree(ui: &mut egui::Ui, solve: &Solve, shown: Shown) -> Option<Seek> {
    let analysis = solve.analysis();
    let known = analysis.method != Method::Unknown;
    let headings = |ui: &mut egui::Ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.weak(stage_columns("time", "turns", "tps")));
    };
    if known {
        ui.horizontal(|ui| {
            ui.label(analysis.method.name());
            ui.weak(&analysis.note);
            headings(ui);
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(analysis.method.name());
            ui.weak(&analysis.note);
        });
        if solve.solution.is_empty() {
            return None;
        }
        // The figures for the whole solve need no method.
        ui.horizontal(headings);
    }
    let seek = analysis.phases.iter().fold(None, |seek, stage| stage_rows(ui, stage, shown).or(seek));

    let turns = solution::turns(&solve.solution);
    ui.horizontal(|ui| {
        // Under the stages' names, which start past the arrow that folds them.
        ui.add_space(if known { ui.spacing().indent } else { 0.0 });
        ui.label("Total");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(stage_columns(&format_time(solve.time), &turns.to_string(), &tps_text(analysis::tps(turns, solve.time))));
        });
    });
    seek
}

/// The figures at the right-hand end of a stage's line, in columns.
fn stage_columns(time: &str, turns: &str, tps: &str) -> egui::RichText {
    egui::RichText::new(format!("{time:>7}{turns:>6}{tps:>6}")).monospace()
}

/// Turns a second, to a tenth.
fn tps_text(tps: Option<f32>) -> String {
    tps.map_or("-".to_owned(), |tps| format!("{tps:.1}"))
}

fn stage_rows(ui: &mut egui::Ui, stage: &analysis::Phase, shown: Shown) -> Option<Seek> {
    // The stage's own line. Returns whether its name was clicked.
    let line = |ui: &mut egui::Ui| -> bool {
        // The stage the replay is in stands out.
        let name = egui::RichText::new(&stage.name);
        let name = if shown.at.is_some_and(|at| stage.start <= at && at < stage.end) { name.strong() } else { name };
        let clicked = if shown.at.is_some() && stage.status != analysis::Status::Skipped {
            let name = ui.add(egui::Label::new(name).selectable(false).sense(egui::Sense::click()));
            name.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Show the solve from here").clicked()
        } else {
            ui.label(name);
            false
        };
        if let Some(detail) = &stage.detail {
            ui.weak(detail);
        }
        if let Some(case) = case_text(stage) {
            ui.label(case).on_hover_text("The case this stage had to deal with");
        }
        if stage.status == analysis::Status::Unfinished {
            ui.colored_label(AMBER, "not finished");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match stage.status {
            analysis::Status::Skipped => ui.weak("skipped"),
            analysis::Status::Done | analysis::Status::Unfinished => {
                // No count where there is nothing to count: waiting, or reaching for the timer.
                let turns = if stage.steps.is_empty() { "-".to_owned() } else { stage.turns().to_string() };
                ui.label(stage_columns(&format_time(stage.time()), &turns, &tps_text(stage.tps())))
            }
        });
        clicked
    };
    let from_start = |clicked: bool| clicked.then_some(Seek::Time(stage.start));
    // A stage with parts folds away; one without starts where the name of
    // one that folds does, past the arrow.
    let indent = ui.spacing().indent;
    if !stage.parts.is_empty() {
        let id = ui.make_persistent_id(("stage", &stage.name));
        let (_, header, body) = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, line)
            .body(|ui| stage.parts.iter().fold(None, |seek, part| stage_rows(ui, part, shown).or(seek)));
        return from_start(header.inner).or(body.and_then(|body| body.inner));
    }
    let mut seek = ui.horizontal(|ui| {
        ui.add_space(indent);
        from_start(line(ui))
    });
    if !stage.steps.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| {
                if let Some(step) = step_links(ui, &stage.steps, stage.first, shown, 11.0, true) {
                    seek.inner = Some(Seek::Step(step));
                }
            });
        });
    }
    seek.inner
}

/// A stage's case as it reads after the stage's name: `37` after `OLL`,
/// but `F2L 12` after `Pair 1`.
fn case_text(stage: &analysis::Phase) -> Option<String> {
    let case = stage.case?;
    Some(if stage.name == case.set().name() { case.short() } else { case.to_string() })
}

/// The pages the window has, of which one is on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    /// The timer, the solves and their replays.
    Solve,
    /// The cases, and how each has gone.
    Algorithms,
}

/// What is drawn on a button that moves a replay.
#[derive(Clone, Copy)]
enum Icon {
    ToStart,
    StepBack,
    Play,
    Pause,
    StepOn,
}

/// A button with a drawn sign on it instead of words: the fonts at hand
/// have no letters for these. Returns whether it was clicked.
fn icon_button(ui: &mut egui::Ui, icon: Icon, hint: &str) -> bool {
    let (area, response) = ui.allocate_exact_size(egui::vec2(32.0, 24.0), egui::Sense::click());
    let look = ui.style().interact(&response);
    let painter = ui.painter();
    painter.rect(area.expand(look.expansion), look.corner_radius, look.weak_bg_fill, look.bg_stroke, egui::StrokeKind::Inside);
    let (centre, ink) = (area.center(), look.fg_stroke.color);
    // An upright bar, and an arrowhead with its point at `tip`, both 12 high.
    let bar = |x: f32| painter.rect_filled(egui::Rect::from_center_size(centre + egui::vec2(x, 0.0), egui::vec2(2.5, 12.0)), 0.5, ink);
    let arrow = |tip: f32, length: f32| {
        let back = centre.x + tip - length;
        let points = vec![egui::pos2(centre.x + tip, centre.y), egui::pos2(back, centre.y - 6.0), egui::pos2(back, centre.y + 6.0)];
        painter.add(egui::Shape::convex_polygon(points, ink, egui::Stroke::NONE));
    };
    match icon {
        Icon::ToStart => {
            bar(-8.0);
            arrow(-6.0, -7.0);
            arrow(1.0, -7.0);
        }
        Icon::StepBack => {
            arrow(-6.0, -9.0);
            bar(5.5);
        }
        Icon::Play => arrow(6.0, 10.0),
        Icon::Pause => {
            bar(-3.0);
            bar(3.0);
        }
        Icon::StepOn => {
            bar(-5.5);
            arrow(6.0, 9.0);
        }
    }
    response.on_hover_text(hint).clicked()
}

/// The stage of the solve that the moment `at` falls in: `F2L, Pair 2 red-green`.
fn stage_at(analysis: &Analysis, at: Duration) -> Option<String> {
    let holding = |stages: &[analysis::Phase]| -> Option<usize> {
        stages.iter().position(|stage| stage.status != analysis::Status::Skipped && stage.start <= at && at < stage.end)
    };
    let name = |stage: &analysis::Phase| {
        let rest = [stage.detail.clone(), case_text(stage)];
        std::iter::once(stage.name.clone()).chain(rest.into_iter().flatten()).collect::<Vec<_>>().join(" ")
    };
    let stage = &analysis.phases[holding(&analysis.phases)?];
    Some(match holding(&stage.parts) {
        Some(part) => format!("{}, {}", stage.name, name(&stage.parts[part])),
        None => name(stage),
    })
}

/// A replay's clock as a bar from the start of the solve to the stop: the
/// stages marked off along it and named, a tick for every turn, and a hand
/// where the clock stands. Returns where it was clicked or dragged to.
fn timeline(ui: &mut egui::Ui, replay: &Replay, analysis: &Analysis) -> Option<Duration> {
    let (response, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 44.0), egui::Sense::click_and_drag());
    let bar = egui::Rect::from_x_y_ranges(
        response.rect.left() + 10.0..=response.rect.right() - 10.0,
        response.rect.bottom() - 22.0..=response.rect.bottom() - 6.0,
    );
    let length = replay.length().as_secs_f32().max(0.001);
    let x = |at: Duration| bar.left() + bar.width() * (at.as_secs_f32() / length).clamp(0.0, 1.0);
    let time_at = |x: f32| Duration::from_secs_f32(((x - bar.left()) / bar.width()).clamp(0.0, 1.0) * length);
    let visuals = ui.visuals();
    let ink = visuals.text_color();

    painter.rect_filled(bar, 3.0, ink.gamma_multiply(0.08));
    // The stages, in two shades turn about, each named above if the name fits.
    let stages = analysis.phases.iter().filter(|stage| stage.status != analysis::Status::Skipped && stage.end > stage.start);
    for (count, stage) in stages.enumerate() {
        let span = egui::Rect::from_x_y_ranges(x(stage.start) + 0.5..=x(stage.end) - 0.5, bar.y_range());
        painter.rect_filled(span, 2.0, ink.gamma_multiply(if count % 2 == 0 { 0.20 } else { 0.34 }));
        // Its parts, by a notch where each begins.
        for part in stage.parts.iter().skip(1) {
            painter.vline(x(part.start), bar.top()..=bar.top() + 7.0, egui::Stroke::new(1.5, visuals.panel_fill));
        }
        let name = painter.layout_no_wrap(stage.name.clone(), egui::FontId::proportional(11.0), visuals.weak_text_color());
        if name.size().x + 6.0 <= span.width() {
            let corner = egui::pos2(span.center().x - name.size().x / 2.0, bar.top() - name.size().y - 3.0);
            painter.galley(corner, name, visuals.weak_text_color());
        }
    }
    let now = x(replay.position());
    painter.rect_filled(egui::Rect::from_x_y_ranges(bar.left()..=now, bar.y_range()), 3.0, visuals.selection.bg_fill.gamma_multiply(0.5));
    for (step, made) in replay.steps().iter().zip(replay.step_ends()) {
        if step.is_turn() {
            painter.vline(x(made), bar.bottom() - 5.0..=bar.bottom(), egui::Stroke::new(1.0, ink.gamma_multiply(0.6)));
        }
    }
    painter.vline(now, bar.top() - 4.0..=bar.bottom() + 4.0, egui::Stroke::new(2.0, visuals.strong_text_color()));

    let seek = response.interact_pointer_pos().map(|pointer| time_at(pointer.x));
    if let Some(pointer) = response.hover_pos() {
        let at = time_at(pointer.x);
        let text = match stage_at(analysis, at) {
            Some(stage) => format!("{}  {stage}", format_time(at)),
            None => format_time(at),
        };
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text_at_pointer(text);
    }
    seek
}

pub struct App {
    link: Link,
    status: Status,
    last_error: Option<String>,
    battery: Option<u8>,
    display: Display,

    /// The sessions of solves, and in `book.session` the timer, the
    /// scramble, inspection and the solves of the session on show:
    /// everything about the attempts themselves.
    book: Logbook,
    scrambles: mpsc::Receiver<Scramble>,
    tab: Tab,
    algorithms: Algorithms,
    /// The solve in the list that is being looked into: its details are
    /// open and the middle of the window is its replay.
    inspecting: Option<usize>,
    /// Its replay. `None` if how its cube started is not known.
    replay: Option<Replay>,
    /// Deleting that solve has been asked for and awaits a yes.
    deleting: bool,
    /// The height of one row of the times list with the gap below it, and
    /// the width of the replay's buttons, as they came out the last time
    /// they were drawn.
    row_pitch: f32,
    controls_width: f32,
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
            book: Logbook::open(options.data),
            scrambles: scramble_supply(context.egui_ctx.clone()),
            tab: Tab::Solve,
            algorithms: Algorithms::new(),
            inspecting: None,
            replay: None,
            deleting: false,
            // First guesses, put right by the first frame.
            row_pitch: 19.0,
            controls_width: 330.0,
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

    /// Opens a solve of the session on show to look into, or with `None`
    /// goes back to the timer.
    fn inspect(&mut self, index: Option<usize>) {
        let solves = self.book.session.solves();
        self.inspecting = index.filter(|&index| index < solves.len());
        self.replay = self.inspecting.and_then(|index| Replay::of(&solves[index]).ok());
        self.deleting = false;
    }

    fn show_session(&mut self, index: usize) {
        if self.book.show_session(index) {
            self.inspect(None);
        }
    }

    /// Goes to a solve that a case came up in, whichever session it is in,
    /// with its replay standing where the case was met.
    fn open_solve(&mut self, open: Open, now: Instant) {
        self.show_tab(Tab::Solve, now);
        if self.tab != Tab::Solve {
            return;
        }
        // Another session's solves take the place of the ones on show.
        self.inspect(None);
        if let Some(index) = self.book.find_solve(open.session, open.solve) {
            self.inspect(Some(index));
            if let Some(replay) = &mut self.replay {
                replay.seek(open.at);
            }
        }
    }

    fn delete_solve(&mut self, index: usize) {
        if self.book.delete_solve(index) {
            self.inspect(None);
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
                self.book.session.cube_synced(state, arrived);
            }
            CubeEvent::Move(event) => {
                // The drawing works in the cube's own terms; the solution, in the solver's.
                self.display.waiting.push_back(event.mv);
                let at = self.happened(event.host, arrived);
                self.book.session.cube_turned(event.mv, event.state, event.orientation, at);
            }
            CubeEvent::Rotation(event) => {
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

    fn set_home(&mut self) {
        self.link.controls.send(Control::SetHome).ok();
    }

    /// Reads the keyboard. Runs first thing each frame, so that the times
    /// taken here are as close as possible to when the keys really moved.
    /// Puts another page on show. Only between solves: the timer's keys
    /// mean nothing on any page but its own.
    fn show_tab(&mut self, tab: Tab, now: Instant) {
        if tab == self.tab || self.book.session.phase(now) != Phase::Idle {
            return;
        }
        self.book.session.cancel_hold();
        self.book.save_changes();
        if tab == Tab::Algorithms {
            self.algorithms.refresh(&mut self.book);
        }
        self.tab = tab;
    }

    fn handle_keys(&mut self, ui: &egui::Ui, now: Instant) {
        if self.renaming.is_some() {
            // The keyboard is busy typing a name. It can only come to this with the timer idle.
            return;
        }
        if self.tab == Tab::Algorithms {
            // No timer here to start. Escape goes back a step: out of
            // what is being typed, out of the case being looked at, and
            // with nothing of the kind, back to the timer.
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) && !self.algorithms.back(&mut self.book) {
                self.show_tab(Tab::Solve, now);
            }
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
                // Held down, the arrow keys go on stepping through a replay.
                egui::Event::Key { key: key @ (egui::Key::ArrowLeft | egui::Key::ArrowRight), pressed: true, repeat: true, .. } => {
                    self.replay_key(key);
                }
                egui::Event::Key { key: egui::Key::Space, pressed: false, .. } => {
                    self.book.session.start_key_up(now);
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
        if idle && key == egui::Key::Space {
            // The timer's key: whatever solve was being looked into is put
            // away, and the middle of the window is the timer's again.
            self.inspect(None);
        }
        if self.book.session.key_down(key == egui::Key::Space, now, SystemTime::now()) {
            // That key stopped the timer, and means nothing else.
            return;
        }
        match key {
            egui::Key::Escape if idle => self.inspect(None),
            egui::Key::Escape => self.book.session.cancel_hold(),
            egui::Key::H if idle => self.set_home(),
            egui::Key::N if idle => self.book.session.skip_scramble(),
            _ if idle => self.replay_key(key),
            _ => {}
        }
    }

    /// The keys that move a replay about.
    fn replay_key(&mut self, key: egui::Key) {
        let Some(replay) = &mut self.replay else {
            return;
        };
        match key {
            egui::Key::ArrowRight => replay.step_forward(),
            egui::Key::ArrowLeft => replay.step_back(),
            egui::Key::Home => replay.reset(),
            _ => {}
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, idle: bool, now: Instant) {
        ui.horizontal(|ui| {
            for (tab, name) in [(Tab::Solve, "Solve"), (Tab::Algorithms, "Algorithms")] {
                let label = ui.add_enabled(idle || self.tab == tab, egui::Button::selectable(self.tab == tab, name));
                if label.clicked() {
                    self.show_tab(tab, now);
                }
            }
            ui.separator();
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
            if self.tab != Tab::Solve {
                // The buttons that follow are about the cube in hand.
                return;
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
            let size = clock_size(ui, text.len());
            ui.label(egui::RichText::new(text).monospace().size(size).color(colour));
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
                    self.inspect(None);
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

    /// The session's figures: the single and the averages as they stand
    /// now, beside the best there has been of each, and the mean of it all.
    fn stats_block(&self, ui: &mut egui::Ui) {
        let (stats, solves) = (self.book.stats(), self.book.session.solves());
        // In columns the width of the longest time: `1:23.45+`.
        let cell = |text: String| egui::RichText::new(format!("{text:>8}")).monospace();
        let or_none = |text: Option<String>| text.unwrap_or("-".to_owned());
        let latest = |averages: &[Option<Average>]| averages.last().copied().flatten().map(|average| average.to_string());
        egui::Grid::new("stats").num_columns(3).spacing([14.0, 3.0]).show(ui, |ui| {
            ui.label("");
            ui.label(cell("current".to_owned()).weak());
            ui.label(cell("best".to_owned()).weak());
            ui.end_row();
            for (name, current, best) in [
                ("Single", solves.last().map(|solve| solve.outcome().to_string()), stats.best),
                ("ao5", latest(&stats.ao5), stats.best_ao5),
                ("ao12", latest(&stats.ao12), stats.best_ao12),
            ] {
                ui.weak(name);
                ui.label(cell(or_none(current)));
                ui.label(cell(or_none(best.map(format_time))));
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.weak("Mean");
            ui.label(egui::RichText::new(or_none(stats.mean.map(format_time))).monospace());
            // The mean has no place for a DNF, so say how many solves it speaks for.
            ui.weak(match (stats.counted, solves.len()) {
                (_, 0) => "no solves yet".to_owned(),
                (1, 1) => "of 1 solve".to_owned(),
                (counted, solves) if counted == solves => format!("of {solves} solves"),
                (counted, solves) => format!("of {counted}; {} DNF", solves - counted),
            });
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
        // goes by the height measured the frame before.
        let (solves, stats) = (self.book.session.solves(), self.book.stats());
        let pitch = self.row_pitch;
        let (mut clicked, mut measured) = (None, pitch);
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, viewport| {
            ui.set_height(solves.len() as f32 * pitch);
            // Places count down the list: the newest solve is at place 0.
            let first = ((viewport.min.y.max(0.0) / pitch) as usize).min(solves.len());
            let visible = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.max_rect().top() + first as f32 * pitch..=ui.max_rect().bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(visible), |ui| {
                // So that each row is the same widget to egui wherever the list is scrolled to.
                ui.skip_ahead_auto_ids(first);
                for place in first..solves.len() {
                    if place as f32 * pitch > viewport.max.y {
                        break;
                    }
                    let index = solves.len() - 1 - place;
                    let (solve, open) = (&solves[index], self.inspecting == Some(index));
                    let average = |averages: &[Option<Average>]| averages.get(index).copied().flatten();
                    let row = times_row(index + 1, solve, average(&stats.ao5), average(&stats.ao12), open, ui.visuals());
                    let hint = if open { "Back to the timer" } else { "Show this solve: its scramble, solution, analysis and replay" };
                    let row_top = ui.cursor().top();
                    if open {
                        // The row of the solve being looked into, marked right across.
                        let band = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), row_top - 1.0..=row_top + pitch - 2.0);
                        ui.painter().rect_filled(band, 3.0, ui.visuals().selection.bg_fill.gamma_multiply(0.6));
                    }
                    let row = ui.add(egui::Label::new(row).selectable(false).sense(egui::Sense::click()));
                    if row.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked() {
                        clicked = Some(index);
                    }
                    measured = ui.cursor().top() - row_top;
                }
            });
        });
        self.row_pitch = measured;
        // Not during a solve: the middle of the window is the timer's then.
        if let Some(index) = clicked.filter(|_| idle) {
            self.inspect((self.inspecting != Some(index)).then_some(index));
        }
    }

    /// The details of the solve being looked into, down the right.
    fn details_column(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(solve) = self.book.session.solves().get(index) else {
            return;
        };
        let mut action = None;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong(format!("Solve {}", index + 1));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Back to the timer (or Escape, or just start the next solve)").clicked() {
                    action = Some(DetailsAction::Close);
                }
            });
        });
        ui.separator();
        // A scroll bar with room of its own, not one laid over the figures at the right-hand edge.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if let Some(asked) = solve_details(ui, solve, self.deleting, self.replay.as_ref()) {
                action = Some(asked);
            }
        });
        match (action, &mut self.replay) {
            (Some(DetailsAction::Show(Seek::Step(step))), Some(replay)) => replay.show_step(step),
            (Some(DetailsAction::Show(Seek::Time(at))), Some(replay)) => replay.seek(at),
            (Some(DetailsAction::Show(_)), None) | (None, _) => {}
            (Some(DetailsAction::Close), _) => self.inspect(None),
            (Some(DetailsAction::AskToDelete), _) => self.deleting = true,
            (Some(DetailsAction::Keep), _) => self.deleting = false,
            (Some(DetailsAction::Delete), _) => self.delete_solve(index),
        }
    }

    /// What stands where the timer does while a replay is on: its clock,
    /// and what stage of the solve that is.
    fn replay_readout(&self, ui: &mut egui::Ui, index: usize) {
        let (Some(replay), Some(solve)) = (&self.replay, self.book.session.solves().get(index)) else {
            return;
        };
        let text = format_time(replay.position());
        let stage = stage_at(solve.analysis(), replay.position());
        ui.vertical_centered(|ui| {
            ui.add_space(6.0);
            let size = clock_size(ui, text.len());
            ui.label(egui::RichText::new(text).monospace().size(size).color(ui.visuals().strong_text_color()));
            ui.weak(match stage {
                Some(stage) => format!("Replay of solve {} - {stage}", index + 1),
                None => format!("Replay of solve {}", index + 1),
            });
        });
    }

    /// The replay's bar of stages, and under it the buttons that move it.
    fn replay_controls(&mut self, ui: &mut egui::Ui, index: usize) {
        let (Some(replay), Some(solve)) = (&mut self.replay, self.book.session.solves().get(index)) else {
            return;
        };
        if let Some(at) = timeline(ui, replay, solve.analysis()) {
            replay.seek(at);
        }
        let width = self.controls_width;
        let row = ui.horizontal(|ui| {
            // In the middle, going by how wide they came out last time.
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            let left = ui.cursor().left();
            if icon_button(ui, Icon::ToStart, "Back to the start (Home)") {
                replay.reset();
            }
            if icon_button(ui, Icon::StepBack, "One step back (Left)") {
                replay.step_back();
            }
            let (icon, hint) = if replay.is_playing() { (Icon::Pause, "Pause") } else { (Icon::Play, "Play") };
            if icon_button(ui, icon, hint) {
                replay.toggle();
            }
            if icon_button(ui, Icon::StepOn, "One step on (Right)") {
                replay.step_forward();
            }
            ui.add_space(14.0);
            if ui.add_enabled(replay.can_go_slower(), egui::Button::new("-").min_size(egui::vec2(24.0, 24.0))).on_hover_text("Slower").clicked() {
                replay.slower();
            }
            ui.label(egui::RichText::new(format!("{:>5}", format!("{}\u{00D7}", replay.speed()))).monospace());
            if ui.add_enabled(replay.can_go_faster(), egui::Button::new("+").min_size(egui::vec2(24.0, 24.0))).on_hover_text("Faster").clicked() {
                replay.faster();
            }
            ui.add_space(14.0);
            ui.label(egui::RichText::new(format!("{} / {}", format_time(replay.position()), format_time(replay.length()))).monospace().weak());
            ui.cursor().left() - left
        });
        self.controls_width = row.inner;
    }

    /// The cube in the middle of the window: the real one as it is turned
    /// and held, or the one in the replay.
    fn cube_view(&mut self, ui: &mut egui::Ui) {
        let scene = match &self.replay {
            // As the solver saw it: what was the top is drawn on top.
            Some(replay) => Scene {
                stickers: replay.cube().colours(),
                turning: replay.turning().map(|(step, progress)| Turning::of_step(step, progress)),
                pose: [0.0, 0.0, 0.0, 1.0],
            },
            None => self.display.scene(),
        };
        let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let pixels = (area.size() * ui.ctx().pixels_per_point()).round();
        let (image, replaced) = self.renderer.render(&self.gpu.device, &self.gpu.queue, &scene, [pixels.x as u32, pixels.y as u32]);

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
        let replaying = self.replay.as_mut().is_some_and(|replay| replay.advance(Duration::from_secs_f32(elapsed)));
        if self.display.advance(elapsed) || replaying || phase == Phase::Running {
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
            self.status_bar(ui, phase == Phase::Idle, now);
            ui.add_space(4.0);
        });
        if self.tab == Tab::Algorithms {
            if let Some(open) = self.algorithms.show(ui, &mut self.book) {
                self.open_solve(open, now);
            }
            self.take_screenshot(&ui.ctx().clone());
            return;
        }
        egui::Panel::top("scramble").show(ui, |ui| {
            ui.add_space(10.0);
            self.scramble_panel(ui);
            ui.add_space(10.0);
        });
        egui::Panel::left("times")
            .resizable(false)
            .exact_size(TIMES_WIDTH)
            .show(ui, |ui| self.times_list(ui, phase == Phase::Idle));
        if let Some(index) = self.inspecting {
            egui::Panel::right("details").resizable(false).exact_size(DETAILS_WIDTH).show(ui, |ui| self.details_column(ui, index));
        }
        // Looking into a solve that has a replay, the middle of the window is the replay's.
        let replaying = self.inspecting.filter(|_| self.replay.is_some());
        if let Some(index) = replaying {
            egui::Panel::bottom("replay").show(ui, |ui| {
                ui.add_space(2.0);
                self.replay_controls(ui, index);
                ui.add_space(6.0);
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            match replaying {
                Some(index) => self.replay_readout(ui, index),
                None => self.timer_display(ui, now),
            }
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
