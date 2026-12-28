//! The Algorithms tab: every case of F2L, OLL and PLL with a picture of it,
//! how often it has come up over all the solves there are, and how it went
//! each time.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use cube::analysis::How;
use cube::cases::{Case, Set};
use cube::logbook::Logbook;
use cube::moves::Face;
use cube::stickers::{Place, Stickers, normal};
use cube::store::{CaseTotals, Occurrence};
use cube::timer::format_time;
use eframe::egui;

/// How wide the column about one case is.
const CASE_WIDTH: f32 = 400.0;
const ROW_HEIGHT: f32 = 50.0;
/// The most times of meeting a case that are listed, the latest ones.
const MOST_LISTED: usize = 200;

/// The colours of the pictures: the cube as it is mostly held for the last
/// layer, yellow on top and green in front, over a white cross.
const WHITE: egui::Color32 = egui::Color32::from_rgb(235, 235, 235);
const YELLOW: egui::Color32 = egui::Color32::from_rgb(240, 205, 20);
const GREEN: egui::Color32 = egui::Color32::from_rgb(40, 165, 75);
const BLUE: egui::Color32 = egui::Color32::from_rgb(40, 100, 215);
const RED: egui::Color32 = egui::Color32::from_rgb(205, 45, 45);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(240, 125, 20);
/// A sticker that is no part of the case.
const BLANK: egui::Color32 = egui::Color32::from_rgb(74, 74, 80);
const BODY: egui::Color32 = egui::Color32::from_rgb(12, 12, 12);

/// A case, or a stage with nothing to do in it.
type Key = (Set, Option<Case>);

/// What the list of cases can be put in order by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Case,
    Count,
    Mean,
    Best,
    Turns,
    Tps,
}

/// The columns of figures: what each is called, what it sorts by, and how
/// far from the left its right-hand edge is.
const COLUMNS: [(&str, Sort, f32); 6] = [
    ("times", Sort::Count, 250.0),
    ("share", Sort::Count, 330.0),
    ("mean", Sort::Mean, 420.0),
    ("best", Sort::Best, 510.0),
    ("turns", Sort::Turns, 600.0),
    ("tps", Sort::Tps, 670.0),
];
/// Where the names of the cases start.
const NAME_AT: f32 = 66.0;

pub struct Algorithms {
    set: Set,
    sort: Sort,
    /// The other way round from how the column sorts when first chosen.
    reversed: bool,
    /// The case whose times are listed at the side.
    chosen: Option<Key>,
    totals: HashMap<Key, CaseTotals>,
    listed: Vec<Occurrence>,
}

impl Algorithms {
    pub fn new() -> Self {
        Self { set: Set::Oll, sort: Sort::Case, reversed: false, chosen: None, totals: HashMap::new(), listed: Vec::new() }
    }

    /// Looks the figures up again: solves may have been added or deleted.
    pub fn refresh(&mut self, book: &mut Logbook) {
        self.totals = book.case_totals().into_iter().map(|totals| ((totals.set, totals.case), totals)).collect();
        self.choose(self.chosen, book);
    }

    /// Puts away the case being looked at. Returns whether there was one.
    pub fn close(&mut self) -> bool {
        self.listed.clear();
        self.chosen.take().is_some()
    }

    fn choose(&mut self, key: Option<Key>, book: &mut Logbook) {
        self.chosen = key;
        self.listed = key.map_or(Vec::new(), |(set, case)| book.occurrences(set, case, MOST_LISTED));
    }

    /// How many times anything of this set came up, skips included.
    fn met(&self, set: Set) -> usize {
        self.totals.values().filter(|totals| totals.set == set).map(|totals| totals.count).sum()
    }

    /// The rows of the set on show, in the order asked for. Cases that
    /// never came up have nothing to be sorted by and go last.
    fn rows(&self) -> Vec<Key> {
        let set = self.set;
        // A pair that is home already is not a stage of its own to skip.
        let skip = (set != Set::F2l).then_some((set, None));
        let mut rows: Vec<Key> = skip.into_iter().chain(set.cases().into_iter().map(|case| (set, Some(case)))).collect();
        if self.sort != Sort::Case {
            let figure = |key: &Key| -> Option<f64> {
                let totals = self.totals.get(key)?;
                Some(match self.sort {
                    Sort::Case => 0.0,
                    Sort::Count => totals.count as f64,
                    Sort::Mean => totals.mean().as_secs_f64(),
                    Sort::Best => -totals.best.as_secs_f64(),
                    Sort::Turns => totals.mean_turns() as f64,
                    Sort::Tps => -(totals.tps()? as f64),
                })
            };
            // The most, the slowest, the longest first: what stands out.
            rows.sort_by(|a, b| match (figure(a), figure(b)) {
                (Some(a), Some(b)) => if self.reversed { a.partial_cmp(&b) } else { b.partial_cmp(&a) }.unwrap_or(Ordering::Equal),
                (a, b) => b.is_some().cmp(&a.is_some()),
            });
        } else if self.reversed {
            rows.reverse();
        }
        rows
    }

    pub fn show(&mut self, ui: &mut egui::Ui, book: &mut Logbook) {
        if let Some(key) = self.chosen {
            let mut close = false;
            egui::Panel::right("case").resizable(false).exact_size(CASE_WIDTH).show(ui, |ui| close = self.case_column(ui, key));
            if close {
                self.close();
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for set in Set::ALL {
                    let name = egui::RichText::new(set.name()).size(18.0);
                    if ui.selectable_label(self.set == set, name).clicked() {
                        self.set = set;
                    }
                    ui.add_space(4.0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.weak(self.summary()));
            });
            ui.add_space(6.0);
            self.headings(ui);
            ui.separator();
            let mut clicked = None;
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let met = self.met(self.set);
                for key in self.rows() {
                    if self.row(ui, key, met) {
                        clicked = Some(key);
                    }
                }
            });
            if let Some(key) = clicked {
                // A second click on the same case puts it away again.
                self.choose((self.chosen != Some(key)).then_some(key), book);
            }
        });
    }

    /// What all the figures of the set on show are figures of.
    fn summary(&self) -> String {
        let met = self.met(self.set);
        let skipped = self.totals.get(&(self.set, None)).map_or(0, |totals| totals.count);
        let times = |count: usize| if count == 1 { "1 time".to_owned() } else { format!("{count} times") };
        match self.set {
            Set::F2l if met == 1 => "1 pair, over all sessions".to_owned(),
            Set::F2l => format!("{met} pairs, over all sessions"),
            set => format!("{} came up {}, skipped {}, over all sessions", set.name(), times(met), times(skipped)),
        }
    }

    /// The names of the columns. A click on one sorts by it; another turns
    /// the order round.
    fn headings(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
        let font = egui::FontId::monospace(13.0);
        let mut heading = |ui: &mut egui::Ui, name: &str, sort: Sort, left: f32, right: f32, align: egui::Align2| {
            let area = egui::Rect::from_x_y_ranges(rect.left() + left..=rect.left() + right, rect.y_range());
            let response = ui.interact(area, ui.scope_id().with(("sort", name)), egui::Sense::click());
            let active = self.sort == sort;
            let colour = if active || response.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
            let at = if align == egui::Align2::LEFT_CENTER { area.left_center() } else { area.right_center() };
            let text = ui.painter().text(at, align, name, font.clone(), colour);
            if active && name != "share" {
                // Which way it is sorted, as an arrowhead after the name.
                let (x, y, half) = (text.right() + 8.0, text.center().y, 3.5);
                let tip = if self.reversed { -half } else { half };
                let points = vec![egui::pos2(x - half, y - tip), egui::pos2(x + half, y - tip), egui::pos2(x, y + tip)];
                ui.painter().add(egui::Shape::convex_polygon(points, colour, egui::Stroke::NONE));
            }
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                (self.sort, self.reversed) = (sort, active && !self.reversed);
            }
        };
        heading(ui, "case", Sort::Case, NAME_AT, NAME_AT + 60.0, egui::Align2::LEFT_CENTER);
        let mut left = NAME_AT + 80.0;
        for (name, sort, right) in COLUMNS {
            heading(ui, name, sort, left, right, egui::Align2::RIGHT_CENTER);
            left = right + 14.0;
        }
    }

    /// One case's line in the list. Returns whether it was clicked.
    fn row(&self, ui: &mut egui::Ui, key: Key, met: usize) -> bool {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), egui::Sense::click());
        if !ui.is_rect_visible(rect) {
            return false;
        }
        let painter = ui.painter();
        if self.chosen == Some(key) {
            painter.rect_filled(rect, 4.0, ui.visuals().selection.bg_fill.gamma_multiply(0.6));
        } else if response.hovered() {
            painter.rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
        }
        let picture = egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0 + ROW_HEIGHT / 2.0, rect.center().y), egui::Vec2::splat(ROW_HEIGHT - 6.0));
        picture_of(painter, picture, key);

        let totals = self.totals.get(&key);
        let colour = if totals.is_some() { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
        let name_at = egui::pos2(rect.left() + NAME_AT, rect.center().y);
        painter.text(name_at, egui::Align2::LEFT_CENTER, name_of(key), egui::FontId::proportional(14.0), colour);
        let figures = match totals {
            Some(totals) => figures_of(totals, met),
            None => ["-"; 6].map(str::to_owned),
        };
        for ((_, _, right), figure) in COLUMNS.into_iter().zip(figures) {
            let at = egui::pos2(rect.left() + right, rect.center().y);
            painter.text(at, egui::Align2::RIGHT_CENTER, figure, egui::FontId::monospace(13.0), colour);
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    /// The column about the chosen case: its picture, its figures, and the
    /// times it came up. Returns whether it was asked to close.
    fn case_column(&self, ui: &mut egui::Ui, key: Key) -> bool {
        let mut close = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.strong(name_of(key));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close = ui.button("Close").clicked());
        });
        ui.separator();
        ui.horizontal(|ui| {
            let (response, painter) = ui.allocate_painter(egui::Vec2::splat(132.0), egui::Sense::hover());
            picture_of(&painter, response.rect, key);
            ui.add_space(8.0);
            let Some(totals) = self.totals.get(&key) else {
                ui.weak("Has not come up yet.");
                return;
            };
            let [times, share, mean, best, turns, tps] = figures_of(totals, self.met(key.0));
            egui::Grid::new("case figures").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                let rows = [("Came up", format!("{times} ({share})")), ("Mean", mean), ("Best", best), ("Turns", turns), ("TPS", tps)];
                // A skip takes no time and no turns.
                for (name, figure) in rows.into_iter().take(if key.1.is_some() { 5 } else { 1 }) {
                    ui.weak(name);
                    ui.label(egui::RichText::new(figure).monospace());
                    ui.end_row();
                }
            });
        });
        ui.add_space(8.0);
        let count = self.totals.get(&key).map_or(0, |totals| totals.count);
        if self.listed.is_empty() {
            return close;
        }
        ui.horizontal(|ui| {
            ui.weak(if count > self.listed.len() { format!("The latest {} of {count} times", self.listed.len()) } else { "Each time it came up".to_owned() });
            if key.1.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.weak(columns("time", "turns", "tps")));
            }
        });
        let now = SystemTime::now();
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for found in &self.listed {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(format!("{}, in a solve of {}", age(found.finished, now), format_time(found.solve_time)));
                    match found.met.how {
                        How::OneLook => {}
                        How::TwoLooks => drop(ui.weak("in two looks")),
                        How::SecondLook => drop(ui.weak("as a second look")),
                    }
                    if key.1.is_some() {
                        let tps = cube::analysis::tps(found.met.turns, found.met.time).map_or("-".to_owned(), |tps| format!("{tps:.1}"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(columns(&format_time(found.met.time), &found.met.turns.to_string(), &tps));
                        });
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.weak(&found.session);
                    if !found.met.moves.is_empty() {
                        ui.label(egui::RichText::new(&found.met.moves).font(egui::FontId::monospace(11.0)));
                    }
                });
            }
        });
        close
    }
}

/// Three figures at the right-hand end of a line, in columns.
fn columns(time: &str, turns: &str, tps: &str) -> egui::RichText {
    egui::RichText::new(format!("{time:>7}{turns:>6}{tps:>6}")).monospace()
}

fn name_of((set, case): Key) -> String {
    case.map_or(format!("{} skip", set.name()), |case| case.to_string())
}

/// A case's figures as the columns have them: times, share, mean, best,
/// turns and turns a second. `met` is how often anything of its set came up.
fn figures_of(totals: &CaseTotals, met: usize) -> [String; 6] {
    let share = format!("{:.1}%", 100.0 * totals.count as f32 / met.max(1) as f32);
    if totals.case.is_none() {
        return [totals.count.to_string(), share, "-".into(), "-".into(), "-".into(), "-".into()];
    }
    let tps = totals.tps().map_or("-".to_owned(), |tps| format!("{tps:.1}"));
    [totals.count.to_string(), share, format_time(totals.mean()), format_time(totals.best), format!("{:.1}", totals.mean_turns()), tps]
}

/// How long ago, roughly.
fn age(then: SystemTime, now: SystemTime) -> String {
    let ago = now.duration_since(then).unwrap_or(Duration::ZERO).as_secs();
    match ago {
        0..60 => "Just now".to_owned(),
        60..3600 => format!("{} min ago", ago / 60),
        3600..86_400 => format!("{} h ago", ago / 3600),
        86_400..172_800 => "Yesterday".to_owned(),
        _ => format!("{} days ago", ago / 86_400),
    }
}

/// The colour a sticker is drawn in. The examples of cases have their cross
/// on the bottom, which a solved cube has yellow; drawn as if turned over
/// sideways, it is white, and the sides change places with it.
fn paint(colour: Face) -> egui::Color32 {
    match colour {
        Face::U => YELLOW,
        Face::D => WHITE,
        Face::F => GREEN,
        Face::B => BLUE,
        Face::R => ORANGE,
        Face::L => RED,
    }
}

/// The sides a piece shows stickers on.
fn sides_at(place: Place) -> impl Iterator<Item = Face> {
    Face::ALL.into_iter().filter(move |&side| {
        let out = normal(side);
        (0..3).any(|axis| out[axis] != 0 && out[axis] == place[axis])
    })
}

/// Draws a case, or for none a stage with nothing to do.
fn picture_of(painter: &egui::Painter, rect: egui::Rect, (set, case): Key) {
    let cube = case.map_or_else(Stickers::solved, Case::example);
    match set {
        Set::F2l => corner_view(painter, rect, &cube),
        Set::Oll => top_view(painter, rect, &cube, false),
        Set::Pll => top_view(painter, rect, &cube, true),
    }
}

/// The last layer from above, the front at the bottom, with the stickers
/// round its rim folded out. For orienting, what matters is where the top's
/// colour shows; for permuting, the colours of the rim and where each piece
/// has to go.
fn top_view(painter: &egui::Painter, rect: egui::Rect, cube: &Stickers, permuting: bool) {
    let size = rect.width().min(rect.height());
    let (rim, gap) = (size * 0.1, size * 0.035);
    let cell = (size - 2.0 * rim - 4.0 * gap) / 3.0;
    let corner = rect.center() - egui::Vec2::splat(size / 2.0);
    // The near edge of row or column `index`, counted from -1.
    let edge = |index: i8| rim + gap + (index + 1) as f32 * (cell + gap);
    let centre_of = |place: Place| corner + egui::vec2(edge(place[0]) + cell / 2.0, edge(place[2]) + cell / 2.0);
    let top = cube.centre(Face::U);

    let inner = egui::Rect::from_min_size(corner + egui::Vec2::splat(rim + gap / 2.0), egui::Vec2::splat(size - 2.0 * rim - gap));
    painter.rect_filled(inner, size * 0.04, BODY);
    for x in -1..=1 {
        for z in -1..=1 {
            let colour = cube.at([x, 1, z], Face::U);
            let square = egui::Rect::from_min_size(corner + egui::vec2(edge(x), edge(z)), egui::Vec2::splat(cell));
            painter.rect_filled(square, size * 0.025, if colour == top || permuting { paint(colour) } else { BLANK });
        }
    }
    for along in -1..=1 {
        let bars = [
            ([along, 1, -1], Face::B, egui::vec2(edge(along), 0.0), egui::vec2(cell, rim)),
            ([along, 1, 1], Face::F, egui::vec2(edge(along), size - rim), egui::vec2(cell, rim)),
            ([-1, 1, along], Face::L, egui::vec2(0.0, edge(along)), egui::vec2(rim, cell)),
            ([1, 1, along], Face::R, egui::vec2(size - rim, edge(along)), egui::vec2(rim, cell)),
        ];
        for (place, side, at, extent) in bars {
            let colour = cube.at(place, side);
            if permuting || colour == top {
                painter.rect_filled(egui::Rect::from_min_size(corner + at, extent), size * 0.02, paint(colour));
            }
        }
    }
    // Small, the arrows would only be a tangle: the rim says it by itself.
    if !permuting || size < 90.0 {
        return;
    }
    // An arrow from each piece that is out of place to where it belongs.
    // Its colours say where that is, the centres being where they started.
    let home_of = |place: Place| {
        sides_at(place).filter(|&side| side != Face::U).fold([0, 1, 0], |home: Place, side| {
            let out = normal(cube.at(place, side));
            [home[0] + out[0], home[1] + out[1], home[2] + out[2]]
        })
    };
    let stroke = egui::Stroke::new(size * 0.02, BODY);
    let places = (-1..=1).flat_map(|x| (-1..=1).map(move |z| [x, 1, z]));
    for place in places.filter(|&place| place != [0, 1, 0]) {
        let home = home_of(place);
        // Two that change places share one arrow with a head at each end.
        let swapped = home_of(home) == place;
        if home == place || (swapped && home < place) {
            continue;
        }
        let along = (centre_of(home) - centre_of(place)).normalized();
        // Well into the tiles at both ends, so that a head is all on the
        // tile it points at and none of it lost in the gap before it.
        let (from, to) = (centre_of(place) + along * cell * 0.08, centre_of(home) - along * cell * 0.08);
        let (back, across) = (along * cell * 0.3, along.rot90() * cell * 0.19);
        let head = |tip: egui::Pos2, back: egui::Vec2| egui::Shape::convex_polygon(vec![tip, tip - back + across, tip - back - across], BODY, egui::Stroke::NONE);
        painter.add(head(to, back));
        if swapped {
            painter.add(head(from, -back));
        }
        painter.line_segment([if swapped { from + back } else { from }, to - back], stroke);
    }
}

/// The cube from above its front right corner, where the pair's slot is:
/// the top, the front to the left and the right side to the right. Only the
/// first two layers are coloured, and of the last layer nothing: where its
/// pieces are is no part of the case.
fn corner_view(painter: &egui::Painter, rect: egui::Rect, cube: &Stickers) {
    let top = cube.centre(Face::U);
    let scale = rect.width().min(rect.height()) / 6.1;
    let project = |point: [f32; 3]| rect.center() + egui::vec2((point[0] - point[2]) * 0.866, (point[0] + point[2]) * 0.5 - point[1]) * scale;
    // A square on `side`, centred `centre` away from the middle of the
    // cube along the side's two other axes and reaching `reach` each way.
    let square = |side: Face, centre: [f32; 3], reach: f32| -> Vec<egui::Pos2> {
        let out = normal(side);
        let axes: Vec<usize> = (0..3).filter(|&axis| out[axis] == 0).collect();
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .into_iter()
            .map(|(a, b)| {
                let mut point = centre;
                (0..3).for_each(|axis| point[axis] += out[axis] as f32 * 1.5);
                point[axes[0]] += a * reach;
                point[axes[1]] += b * reach;
                project(point)
            })
            .collect()
    };
    for side in [Face::U, Face::F, Face::R] {
        painter.add(egui::Shape::convex_polygon(square(side, [0.0; 3], 1.5), BODY, egui::Stroke::NONE));
        let out = normal(side);
        let axes: Vec<usize> = (0..3).filter(|&axis| out[axis] == 0).collect();
        for a in -1..=1 {
            for b in -1..=1 {
                let mut place: Place = out;
                (place[axes[0]], place[axes[1]]) = (a, b);
                let of_last_layer = sides_at(place).any(|side| cube.at(place, side) == top);
                let colour = if of_last_layer { BLANK } else { paint(cube.at(place, side)) };
                let mut centre = [0.0; 3];
                (centre[axes[0]], centre[axes[1]]) = (a as f32, b as f32);
                painter.add(egui::Shape::convex_polygon(square(side, centre, 0.43), colour, egui::Stroke::NONE));
            }
        }
    }
}
