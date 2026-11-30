//! Long work (exports, transcripts, copies): how an app describes it ([`Job`]), and what Canopy, or an app running
//! alone, shows about it: a button with how far along it is and the list behind it ([`jobs_button`]), what went wrong
//! ([`Problems`]), and the question before the window closes on it ([`Leaving`]).

use crate::paint::{Icon, leaf};
use crate::theme::{Accent, Mood, color, font};
use crate::widgets::{icon_button, muted, primary_button, quiet_button};
use egui::{Align, Align2, Context, CursorIcon, Id, Layout, Order, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

/// Work that's over sooner than this never shows, so the button doesn't flash by.
const SHOW_AFTER: Duration = Duration::from_millis(600);

/// Work that took this long gets a Windows notification when it's done, for someone who has moved on to another window.
/// Anything quicker is over while whoever started it is still looking, even with another window in front: a file
/// dropped from Explorer leaves Explorer there.
pub const LONG_WORK: Duration = Duration::from_secs(5);

/// Something that takes a while, as the app doing it describes it whenever it's asked ([`crate::CanopyApp::jobs`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// What [`crate::CanopyApp::stop_job`] calls it; the same from start to finish.
    pub id: String,
    /// What it is: "Exporting Survival ep 1".
    pub title: String,
    /// What it's doing now, when there's something to add: "Listening (2 of 5)".
    pub detail: String,
    /// How far along it is, 0 to 1; None when there's no telling.
    pub progress: Option<f32>,
    /// When it got going; None while it waits its turn.
    pub started: Option<Instant>,
    /// How far along it was then: 0, unless it was going already when it was first seen. The time left is worked out
    /// from there.
    pub from: f32,
    /// Whether it can be stopped.
    pub stops: bool,
    /// Whether it carries on after the window closes (Video Chat's engine does), so closing doesn't have to ask.
    pub outlives: bool,
}

impl Job {
    /// Work that's going on and can be stopped, with nothing known yet about how far along it is.
    pub fn new(id: impl Into<String>, title: impl Into<String>, started: Instant) -> Self {
        Self { id: id.into(), title: title.into(), detail: String::new(), progress: None, started: Some(started), from: 0.0, stops: true, outlives: false }
    }

    /// What the list says under its title: "42% · about 3 min left".
    pub fn status(&self, now: Instant) -> String {
        let Some(started) = self.started else {
            return if self.detail.is_empty() { "Waiting its turn".into() } else { self.detail.clone() };
        };
        let elapsed = now.saturating_duration_since(started);
        let mut parts = Vec::new();
        if let Some(progress) = self.progress {
            parts.push(percent(progress));
        }
        if !self.detail.is_empty() {
            parts.push(self.detail.clone());
        }
        match self.progress {
            Some(progress) => parts.extend(time_left(progress, self.from, elapsed)),
            None => parts.push(clock(elapsed)),
        }
        parts.join(" · ")
    }
}

fn percent(progress: f32) -> String {
    // 100% is for when it's done.
    format!("{}%", ((progress.clamp(0.0, 1.0) * 100.0) as u32).min(99))
}

/// Roughly how much longer, once there's enough to go on: how long it took from `from` to `progress`. The steps are
/// coarse, so it doesn't jump about.
fn time_left(progress: f32, from: f32, elapsed: Duration) -> Option<String> {
    let gone = progress - from;
    if gone < 0.02 || elapsed < Duration::from_secs(4) {
        return None;
    }
    let left = elapsed.as_secs_f64() * (1.0 - progress.min(1.0) as f64) / gone as f64;
    let minutes = (left / 60.0).ceil() as u64;
    Some(if left < 10.0 {
        "a few seconds left".into()
    } else if left < 60.0 {
        "less than a minute left".into()
    } else if minutes < 60 {
        format!("about {minutes} min left")
    } else {
        match (minutes / 60, minutes % 60 / 5 * 5) {
            (hours, 0) => format!("about {hours} h left"),
            (hours, minutes) => format!("about {hours} h {minutes} min left"),
        }
    })
}

/// Time gone by: 0:42, 12:05, 1:02:03.
fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// A job, whose it is, and the space it's in when that's not the one on screen.
#[derive(Debug, Clone)]
pub struct ShownJob {
    pub app: &'static str,
    pub accent: Accent,
    pub space: Option<String>,
    pub job: Job,
}

/// What was picked in the list of jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobsChoice {
    /// Stop this one (its place in the list given).
    Stop(usize),
    /// Don't close when they're done after all.
    StayOpen,
}

/// A button that's there while there's work going on, with how far along it is; clicking it lists all of it. `closing`
/// says the window closes when it's done.
pub fn jobs_button(ui: &mut Ui, jobs: &[ShownJob], closing: bool) -> Option<JobsChoice> {
    let now = Instant::now();
    if jobs.is_empty() {
        return None;
    }
    // Keeps the clock, the estimate and the turning ring moving.
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    if !jobs.iter().any(|shown| shown.job.started.is_none_or(|at| now.saturating_duration_since(at) > SHOW_AFTER)) {
        return None;
    }
    let first = jobs.iter().find(|shown| shown.job.progress.is_some()).or_else(|| jobs.iter().find(|shown| shown.job.started.is_some())).unwrap_or(&jobs[0]);
    let mut label = first.job.progress.map_or("Working".to_owned(), percent);
    if jobs.len() > 1 {
        label.push_str(&format!(" +{}", jobs.len() - 1));
    }
    let width = ui.painter().layout_no_wrap(label.clone(), font::ui(14.0), color::INK).size().x + 42.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 8, if response.hovered() { color::VEIL_STRONG } else { color::SELECT_FILL });
    painter.rect_stroke(rect, 8, Stroke::new(1.0, color::SELECT_LINE), StrokeKind::Inside);
    ring(ui, Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(14.0, 14.0)), first.job.progress);
    painter.text(pos2(rect.left() + 32.0, rect.center().y), Align2::LEFT_CENTER, &label, font::ui(14.0), color::INK);
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 10, Stroke::new(2.0, color::LEAF), StrokeKind::Outside);
    }
    let said = format!("{}: {}", first.job.title, first.job.status(now));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let mut choice = None;
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(360.0)
        .frame(solid(ui))
        .show(|ui| {
            ui.set_width(360.0);
            // Without a least height it would keep the one it opened with, whatever came after.
            egui::ScrollArea::vertical().min_scrolled_height(420.0).max_height(420.0).show(ui, |ui| {
                for (index, shown) in jobs.iter().enumerate() {
                    if index > 0 {
                        ui.separator();
                    }
                    if row(ui, shown, now, true) {
                        choice = Some(JobsChoice::Stop(index));
                    }
                }
            });
            if closing {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(muted("The window closes when this is done."));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if quiet_button(ui, "Stay open", None).clicked() {
                            choice = Some(JobsChoice::StayOpen);
                        }
                    });
                });
            }
        });
    if choice.is_none() && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response)) {
        response.on_hover_text(said);
    }
    choice
}

/// What these are drawn on. It's solid, so nothing behind shows through the words.
fn solid(ui: &Ui) -> egui::Frame {
    egui::Frame::popup(ui.style()).fill(Mood::Tide.pane_solid().to_opaque()).inner_margin(12)
}

/// One job: its title, how it's going, and Stop. Whether Stop was clicked.
fn row(ui: &mut Ui, shown: &ShownJob, now: Instant, with_stop: bool) -> bool {
    let mut stop = false;
    let job = &shown.job;
    ui.horizontal(|ui| {
        let (mark, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
        leaf(ui.painter(), Rect::from_center_size(mark.center(), vec2(13.0, 13.0)), shown.accent.color());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if with_stop && job.stops {
                stop = quiet_button(ui, "Stop", None).clicked();
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(&job.title).truncate()).on_hover_text(&job.title);
            });
        });
    });
    if let Some(progress) = job.progress {
        ui.add(egui::ProgressBar::new(progress).desired_height(6.0).fill(color::LEAF).corner_radius(3));
    }
    let place = shown.space.as_ref().map_or(shown.app.to_owned(), |space| format!("{} in {space}", shown.app));
    ui.add(egui::Label::new(RichText::new(format!("{place} · {}", job.status(now))).font(font::ui(12.0)).color(color::INK_MUTED)).wrap());
    stop
}

/// A ring filled as far as `progress`, or a piece of one going round when there's no telling.
fn ring(ui: &Ui, rect: Rect, progress: Option<f32>) {
    let (center, radius) = (rect.center(), rect.width() / 2.0);
    let painter = ui.painter();
    painter.circle_stroke(center, radius, Stroke::new(2.5, color::VEIL_STRONG));
    let (from, length) = match progress {
        Some(progress) => (0.0, progress.clamp(0.02, 1.0)),
        None => (((ui.input(|i| i.time) * 4.0).floor() / 8.0).fract() as f32, 0.25),
    };
    let points = (0..=24)
        .map(|n| {
            let angle = (from + length * n as f32 / 24.0) * TAU - TAU / 4.0;
            center + radius * vec2(angle.cos(), angle.sin())
        })
        .collect();
    painter.add(Shape::line(points, Stroke::new(2.5, color::LEAF)));
}

/// What has just ended, for someone who isn't looking at the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub title: String,
    pub text: String,
    /// It went wrong.
    pub failed: bool,
}

/// What went wrong, on cards at the top right that stay until they're dismissed.
#[derive(Default)]
pub struct Problems {
    list: Vec<(String, String)>,
}

impl Problems {
    /// `text` went wrong in `from` (an app). The same thing twice is one card.
    pub fn push(&mut self, from: &str, text: impl Into<String>) {
        let problem = (from.to_owned(), text.into());
        self.list.retain(|p| p != &problem);
        self.list.push(problem);
    }

    /// The problems, newest last (for tests).
    pub fn texts(&self) -> Vec<&str> {
        self.list.iter().map(|(_, text)| text.as_str()).collect()
    }

    /// Draws the newest few with their top right at `corner`.
    pub fn show(&mut self, ctx: &Context, corner: Pos2) {
        const SHOWN: usize = 3;
        let (mut dismiss, mut all) = (None, false);
        if self.list.is_empty() {
            return;
        }
        egui::Area::new(Id::NULL.with("canopy-problems")).order(Order::Foreground).pivot(Align2::RIGHT_TOP).fixed_pos(corner).show(ctx, |ui| {
            ui.set_width(360.0);
            for (index, (from, text)) in self.list.iter().enumerate().rev().take(SHOWN) {
                let card = egui::Frame::new()
                    .fill(Mood::Ember.pane_solid().to_opaque())
                    .stroke(Stroke::new(1.0, color::DANGER.gamma_multiply(0.7)))
                    .corner_radius(10)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(336.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{from}: something went wrong")).font(font::bold(14.0)).color(color::DANGER));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, Icon::Close, "Dismiss", false).clicked() {
                                    dismiss = Some(index);
                                }
                            });
                        });
                        ui.add(egui::Label::new(RichText::new(text).color(color::INK)).wrap());
                        ui.add_space(4.0);
                        if quiet_button(ui, "Copy", None).clicked() {
                            ui.ctx().copy_text(format!("{from}: {text}"));
                        }
                    });
                card.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Alert, true, format!("{from}: {text}")));
                ui.add_space(6.0);
            }
            if self.list.len() > SHOWN {
                ui.horizontal(|ui| {
                    ui.label(muted(format!("and {} more", self.list.len() - SHOWN)));
                    all = quiet_button(ui, "Dismiss all", None).clicked();
                });
            }
        });
        if all {
            self.list.clear();
        } else if let Some(index) = dismiss {
            self.list.remove(index);
        }
    }
}

/// When the window may close. Closing it while there's work that would be lost asks first: keep it open, close it when
/// that's done, or stop it and close.
#[derive(Default)]
pub struct Leaving {
    state: Leave,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Leave {
    #[default]
    Staying,
    Asking,
    WhenDone,
    /// Stopped everything (when), and waiting for it to clean up after itself.
    Stopping(Instant),
    Going,
}

/// Stopped work gets this long to clean up after itself before the window closes anyway.
const CLEAN_UP: Duration = Duration::from_secs(10);

impl Leaving {
    /// Call on every [`eframe::App::logic`], which runs while the window is minimized too. `busy` is whether there's
    /// work that closing would end.
    pub fn logic(&mut self, ctx: &Context, busy: bool) {
        let asked = ctx.input(|i| i.viewport().close_requested());
        let close = |leave: &mut Leave| {
            *leave = Leave::Going;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        };
        match self.state {
            Leave::Going => return,
            Leave::Stopping(at) if !busy || at.elapsed() > CLEAN_UP => return close(&mut self.state),
            Leave::WhenDone if !busy => return close(&mut self.state),
            Leave::Asking if !busy => self.state = Leave::Staying,
            _ => {}
        }
        if asked && busy {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !matches!(self.state, Leave::Stopping(_)) {
                self.state = Leave::Asking;
                // It may have been closed from the taskbar, with the window out of sight.
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        if matches!(self.state, Leave::WhenDone | Leave::Stopping(_)) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Draws the question while there is one. True when everything should be stopped now; the window closes once it
    /// has been.
    pub fn show(&mut self, ctx: &Context, program: &str, jobs: &[ShownJob]) -> bool {
        let stopping = matches!(self.state, Leave::Stopping(_));
        if self.state != Leave::Asking && !stopping {
            return false;
        }
        let now = Instant::now();
        let before = self.state;
        let frame = egui::Frame::window(&ctx.global_style()).fill(Mood::Tide.pane_solid().to_opaque()).inner_margin(20);
        let modal = egui::Modal::new(Id::NULL.with("canopy-leaving")).frame(frame).show(ctx, |ui| {
            ui.set_width(440.0);
            if stopping {
                ui.label(RichText::new("Stopping").font(font::display(22.0)));
                ui.label(muted("Cleaning up, then closing."));
                return;
            }
            ui.label(RichText::new("Still working").font(font::display(22.0)));
            ui.label(muted(format!("Closing {program} now would stop this, and it would have to start over:")));
            ui.add_space(8.0);
            egui::ScrollArea::vertical().min_scrolled_height(260.0).max_height(260.0).show(ui, |ui| {
                for shown in jobs.iter().filter(|shown| !shown.job.outlives) {
                    row(ui, shown, now, false);
                    ui.add_space(6.0);
                }
            });
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, "Keep it open", Mood::Tide).clicked() {
                    self.state = Leave::Staying;
                }
                if quiet_button(ui, "Close when it's done", None).on_hover_text("Minimizes the window until then").clicked() {
                    self.state = Leave::WhenDone;
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                if quiet_button(ui, "Stop and close", None).clicked() {
                    self.state = Leave::Stopping(now);
                }
            });
        });
        if self.state == before && !stopping && modal.should_close() {
            self.state = Leave::Staying;
        }
        self.state == Leave::Stopping(now)
    }

    /// Whether the question is up (the apps leave the keyboard alone).
    pub fn asking(&self) -> bool {
        matches!(self.state, Leave::Asking | Leave::Stopping(_))
    }

    /// Whether the window closes when the work is done.
    pub fn when_done(&self) -> bool {
        self.state == Leave::WhenDone
    }

    /// Doesn't close when the work is done after all: it was asked for, or something went wrong that has to be seen.
    pub fn stay(&mut self) {
        if self.state == Leave::WhenDone {
            self.state = Leave::Staying;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{RawInput, ViewportEvent, ViewportId};

    #[test]
    fn a_job_says_how_far_along_it_is_and_how_much_longer() {
        let now = Instant::now();
        let mut job = Job::new("export", "Exporting", now - Duration::from_secs(60));
        assert_eq!(job.status(now), "1:00", "nothing known but the time gone by");
        job.detail = "Listening (2 of 5)".into();
        assert_eq!(job.status(now), "Listening (2 of 5) · 1:00");
        job.detail.clear();
        job.progress = Some(0.25);
        assert_eq!(job.status(now), "25% · about 3 min left");
        job.progress = Some(1.0);
        assert_eq!(job.status(now), "99% · a few seconds left", "100% is for when it's done");
        job.started = Some(now - Duration::from_secs(2));
        assert_eq!(job.status(now), "99%", "too soon to say");
        job.started = None;
        assert_eq!(job.status(now), "Waiting its turn");
    }

    #[test]
    fn the_time_left_is_rough_on_purpose() {
        let left = |progress: f32, seconds: u64| time_left(progress, 0.0, Duration::from_secs(seconds));
        assert_eq!(left(0.01, 600), None, "not enough done");
        assert_eq!(left(0.5, 3), None, "not enough time");
        assert_eq!(left(0.95, 100).as_deref(), Some("a few seconds left"));
        assert_eq!(left(0.75, 120).as_deref(), Some("less than a minute left"));
        assert_eq!(left(0.5, 61).as_deref(), Some("about 2 min left"));
        assert_eq!(left(0.25, 1200).as_deref(), Some("about 1 h left"));
        assert_eq!(left(0.1, 567).as_deref(), Some("about 1 h 25 min left"));
        // Already half done when it was first seen: a minute for the next 10% is four more for the rest.
        assert_eq!(time_left(0.6, 0.5, Duration::from_secs(60)).as_deref(), Some("about 4 min left"));
        assert_eq!(time_left(0.51, 0.5, Duration::from_secs(60)), None);
        assert_eq!((clock(Duration::from_secs(42)), clock(Duration::from_secs(3723))), ("0:42".into(), "1:02:03".into()));
    }

    /// Draws the button with some jobs (and whatever it opens). Returns the texts there, each with whether all of it
    /// can be seen.
    fn button_frame(ctx: &Context, jobs: &[ShownJob], events: Vec<egui::Event>) -> Vec<(String, Rect, bool)> {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 900.0));
        let input = RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            jobs_button(ui, jobs, false);
        });
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for shape in &output.shapes {
            if let Shape::Text(text) = &shape.shape {
                let rect = text.visual_bounding_rect();
                texts.push((text.galley.text().to_owned(), rect, shape.clip_rect.contains_rect(rect)));
            }
        }
        texts
    }

    #[test]
    fn the_list_shows_every_job_also_those_that_come_while_its_open() {
        let ctx = Context::default();
        crate::install(&ctx);
        let long_ago = Instant::now() - Duration::from_secs(60);
        let jobs = |count: usize| -> Vec<ShownJob> {
            let job = |n| Job { progress: Some(0.1), ..Job::new(format!("job-{n}"), format!("Exporting part {n}"), long_ago) };
            (0..count).map(|n| ShownJob { app: "StreamCuts", accent: Accent::Leaf, space: None, job: job(n) }).collect()
        };
        let button = button_frame(&ctx, &jobs(1), Vec::new()).remove(0).1.center();
        let press = |pressed| egui::Event::PointerButton { pos: button, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        button_frame(&ctx, &jobs(1), vec![egui::Event::PointerMoved(button), press(true), press(false)]);
        for count in [1, 2, 3, 5, 2] {
            let mut texts = Vec::new();
            for _ in 0..6 {
                texts = button_frame(&ctx, &jobs(count), Vec::new());
            }
            let statuses: Vec<bool> = texts.iter().filter(|(text, ..)| text.starts_with("StreamCuts · 10%")).map(|(.., whole)| *whole).collect();
            assert_eq!(statuses, vec![true; count], "with {count} jobs: {texts:?}");
        }
    }

    /// Runs `leaving` for a frame, as the window being asked to close (or not); what it asked the window to do.
    fn frame(ctx: &Context, leaving: &mut Leaving, close: bool, busy: bool) -> Vec<ViewportCommand> {
        let mut input = RawInput::default();
        if close {
            input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
        }
        let mut output = ctx.run_ui(input, |ui| leaving.logic(ui.ctx(), busy));
        output.textures_delta.clear();
        output.viewport_output[&ViewportId::ROOT].commands.clone()
    }

    #[test]
    fn closing_asks_only_when_work_would_be_lost() {
        let ctx = Context::default();
        let mut leaving = Leaving::default();
        assert!(!frame(&ctx, &mut leaving, true, false).contains(&ViewportCommand::CancelClose), "nothing to lose");
        assert!(!leaving.asking());
        // With work going on it stays open, comes to the front and asks, also when it was minimized.
        let commands = frame(&ctx, &mut leaving, true, true);
        assert!(commands.contains(&ViewportCommand::CancelClose) && commands.contains(&ViewportCommand::Minimized(false)), "{commands:?}");
        assert!(leaving.asking());
        // It's over before there's an answer: there's nothing left to ask, and nothing closes by itself.
        assert!(!frame(&ctx, &mut leaving, false, false).contains(&ViewportCommand::Close));
        assert!(!leaving.asking());
    }

    #[test]
    fn it_closes_when_the_work_is_done_unless_something_goes_wrong() {
        let ctx = Context::default();
        let mut leaving = Leaving { state: Leave::WhenDone };
        assert!(!frame(&ctx, &mut leaving, false, true).contains(&ViewportCommand::Close));
        // A problem has to be seen, so the window stays.
        leaving.stay();
        assert!(!frame(&ctx, &mut leaving, false, false).contains(&ViewportCommand::Close));

        leaving.state = Leave::WhenDone;
        assert!(frame(&ctx, &mut leaving, false, false).contains(&ViewportCommand::Close));
        // The close that follows isn't asked about, whatever has started since.
        assert!(!frame(&ctx, &mut leaving, true, true).contains(&ViewportCommand::CancelClose));
    }

    #[test]
    fn stopping_waits_for_the_clean_up_but_not_forever() {
        let ctx = Context::default();
        let mut leaving = Leaving { state: Leave::Stopping(Instant::now()) };
        let commands = frame(&ctx, &mut leaving, true, true);
        assert!(commands.contains(&ViewportCommand::CancelClose) && !commands.contains(&ViewportCommand::Close), "{commands:?}");
        assert!(frame(&ctx, &mut leaving, false, false).contains(&ViewportCommand::Close));
        let mut stuck = Leaving { state: Leave::Stopping(Instant::now() - CLEAN_UP - Duration::from_secs(1)) };
        assert!(frame(&ctx, &mut stuck, false, true).contains(&ViewportCommand::Close));
    }

    #[test]
    fn the_same_problem_twice_is_one_card() {
        let mut problems = Problems::default();
        problems.push("StreamCuts", "no room on the disk");
        problems.push("Folio", "can't read it");
        problems.push("StreamCuts", "no room on the disk");
        assert_eq!(problems.texts(), ["can't read it", "no room on the disk"]);
    }
}
