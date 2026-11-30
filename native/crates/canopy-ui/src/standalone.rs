//! Runs one app in its own window: what each app's own exe does when it isn't inside Canopy.

use crate::app::{AppDescriptor, CanopyApp, Host, SharedFile};
use crate::jobs::{Ended, JobsChoice, LONG_WORK, Leaving, Problems, ShownJob, jobs_button};
use crate::notify::Notifier;
use crate::paint::paint_ground;
use crate::theme::{Mood, color, font, install};
use egui::{Align2, Order, Rect, UiBuilder, UserAttentionType, ViewportCommand, pos2, vec2};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Alone {
    name: &'static str,
    toasts: Vec<(String, Instant)>,
    problems: Problems,
    /// For a notification when nobody's looking.
    ended: Vec<Ended>,
}

impl Host for Alone {
    fn toast(&mut self, text: String) {
        self.toasts.push((text, Instant::now()));
    }
    fn exported(&mut self, path: PathBuf) {
        let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.ended.push(Ended { title: "Export finished".into(), text: name.clone(), failed: false });
        self.toast(format!("Saved {name} to {folder}"));
    }
    fn done(&mut self, text: String, started: Instant) {
        if started.elapsed() >= LONG_WORK {
            self.ended.push(Ended { title: self.name.into(), text: text.clone(), failed: false });
        }
        self.toast(text);
    }
    fn error(&mut self, text: String) {
        self.ended.push(Ended { title: format!("{}: something went wrong", self.name), text: text.clone(), failed: true });
        self.problems.push(self.name, text);
    }
}

struct Standalone {
    app: Box<dyn CanopyApp>,
    toasts: Alone,
    leaving: Leaving,
    descriptor: &'static AppDescriptor,
    title: String,
    name: &'static str,
}

impl Standalone {
    fn jobs(&self) -> Vec<ShownJob> {
        let app = self.descriptor;
        self.app.jobs().into_iter().map(|job| ShownJob { app: app.name, accent: app.accent, space: None, job }).collect()
    }

    /// Stops everything that closing would end anyway.
    fn stop_all(&mut self) {
        for job in self.app.jobs().iter().filter(|job| !job.outlives) {
            self.app.stop_job(&job.id);
        }
    }

    /// Says what has ended to someone who isn't looking.
    fn announce(&mut self, ctx: &egui::Context) {
        let ended = std::mem::take(&mut self.toasts.ended);
        // What went wrong has to be seen, so the window doesn't close by itself on it.
        if ended.iter().any(|e| e.failed) {
            self.leaving.stay();
        }
        if ended.is_empty() || ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
        let notifier = Notifier { program: self.name, icon_png: self.descriptor.icon_png };
        for Ended { title, text, .. } in ended {
            let ctx = ctx.clone();
            notifier.show(&title, &text, move || show_window(&ctx));
        }
    }
}

/// Brings the window back (from a click on a notification).
pub fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

impl eframe::App for Standalone {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.tick(ctx, &mut self.toasts);
        self.announce(ctx);
        let jobs = self.app.jobs();
        if !jobs.is_empty() {
            // Work wakes the window when it ends, unless it ended badly, which shouldn't go unnoticed either.
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        self.leaving.logic(ctx, jobs.iter().any(|job| !job.outlives));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let rect = ui.max_rect();
        paint_ground(ui.painter(), rect, Mood::Ember);
        let dropped: Vec<SharedFile> = ui.ctx().input(|input| input.raw.dropped_files.iter().map(|file| file.path().to_path_buf()).filter(|path| !path.as_os_str().is_empty()).map(SharedFile::new).collect());
        if !dropped.is_empty() {
            let position = crate::app::os_drop_position(ui.ctx());
            let receipt = match position {
                Some(position) => self.app.receive_at(dropped, position, &mut self.toasts),
                None => self.app.receive(dropped, &mut self.toasts),
            };
            if let Some(note) = receipt.note {
                self.toasts.toast(note);
            } else if !receipt.skipped.is_empty() {
                self.toasts.toast(format!("{} can't open {}", self.name, receipt.skipped.join(", ")));
            }
        }
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(6.0)), |ui| self.app.ui(ui, &mut self.toasts));

        let title = match self.app.title() {
            t if t.is_empty() => self.name.to_string(),
            t => format!("{t} — {}", self.name),
        };
        if title != self.title {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        let jobs = self.jobs();
        let mut choice = None;
        egui::Area::new(egui::Id::NULL.with("standalone-jobs")).order(Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(rect.max - vec2(14.0, 14.0)).show(ui.ctx(), |ui| {
            choice = jobs_button(ui, &jobs, self.leaving.when_done());
        });
        match choice {
            Some(JobsChoice::Stop(index)) => self.app.stop_job(&jobs[index].job.id),
            Some(JobsChoice::StayOpen) => self.leaving.stay(),
            None => {}
        }
        self.toasts.problems.show(ui.ctx(), pos2(rect.right() - 14.0, rect.top() + 14.0));
        if self.leaving.show(ui.ctx(), self.name, &jobs) {
            self.stop_all();
        }

        self.toasts.toasts.retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
        if let Some((text, _)) = self.toasts.toasts.last() {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("standalone-toast")));
            let galley = painter.layout_no_wrap(text.clone(), font::ui(13.0), color::SELECT_INK);
            let size = galley.size() + vec2(24.0, 12.0);
            let toast = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 28.0), size);
            painter.rect_filled(toast, 99, Mood::Ember.pane_solid());
            painter.rect_filled(toast, 99, color::SELECT_FILL);
            painter.text(toast.center(), Align2::CENTER_CENTER, text, font::ui(13.0), color::SELECT_INK);
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self) {
        // Whatever is still going on can't be kept, but it gets a moment to clean up after itself.
        self.stop_all();
        let (ctx, until) = (egui::Context::default(), Instant::now() + Duration::from_secs(5));
        while self.app.jobs().iter().any(|job| !job.outlives) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            self.app.tick(&ctx, &mut self.toasts);
        }
        if let Err(error) = self.app.save() {
            eprintln!("{} couldn't save on close: {error}", self.name);
        }
        Notifier::flush();
    }
}

/// Opens the app alone, with its standalone folders (Documents and AppData). Files given on the command line open in it.
pub fn run_standalone(descriptor: &'static AppDescriptor) -> eframe::Result {
    crate::log_crashes(descriptor.name);
    let mut viewport = egui::ViewportBuilder::default().with_title(descriptor.name).with_inner_size([1440.0, 900.0]).with_min_inner_size([960.0, 640.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(descriptor.icon_png) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        descriptor.name,
        options,
        Box::new(move |creation| {
            install(&creation.egui_ctx);
            let mut app = (descriptor.create)(descriptor.standalone_place(), &creation.egui_ctx);
            let mut toasts = Alone { name: descriptor.name, toasts: Vec::new(), problems: Problems::default(), ended: Vec::new() };
            let opened: Vec<SharedFile> = std::env::args().skip(1).filter(|arg| !arg.starts_with('-')).map(SharedFile::new).filter(|file| file.path.is_file()).collect();
            if !opened.is_empty() {
                app.receive(opened, &mut toasts);
            }
            Ok(Box::new(Standalone { app, toasts, leaving: Leaving::default(), descriptor, title: String::new(), name: descriptor.name }))
        }),
    )
}
