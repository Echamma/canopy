//! The interface between Canopy and its apps. Apps are libraries: Canopy shows each one in a pane of its window,
//! and each app's own exe shows it alone (see [`crate::run_standalone`]). Both go through the same trait.

use crate::jobs::Job;
use crate::theme::Accent;
use canopy_core::files::{Kind, kind_of};
use canopy_core::spaces::SpacePaths;
use std::path::PathBuf;
use std::time::Instant;

/// A file handed to an app: dragged from Canopy's sidebar, sent from a menu, or dropped from Explorer.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedFile {
    pub path: PathBuf,
    pub name: String,
    pub kind: Kind,
}

impl SharedFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self { kind: kind_of(&name), name, path }
    }
}

/// The payload of a drag inside a Canopy window, so an app can tell where a file was dropped on it.
#[derive(Debug, Clone)]
pub struct DraggedFiles(pub Vec<SharedFile>);

/// Position of an OS file drop in egui window coordinates. Windows OLE drag events do not update
/// winit's cursor position, so query the screen cursor at delivery instead of using a stale hover.
pub fn os_drop_position(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct Point { x: i32, y: i32 }
        #[link(name = "user32")]
        unsafe extern "system" { fn GetCursorPos(point: *mut Point) -> i32; }
        let mut point = Point { x: 0, y: 0 };
        // GetCursorPos writes a POINT and has no retained pointer.
        if unsafe { GetCursorPos(&mut point) } != 0 {
            if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                let scale = ctx.pixels_per_point();
                return Some(screen_to_window(egui::pos2(point.x as f32, point.y as f32), rect, scale));
            }
        }
    }
    ctx.input(|i| i.pointer.hover_pos())
}

#[cfg(any(target_os = "windows", test))]
fn screen_to_window(screen: egui::Pos2, inner_rect: egui::Rect, pixels_per_point: f32) -> egui::Pos2 {
    egui::pos2(screen.x / pixels_per_point - inner_rect.left(), screen.y / pixels_per_point - inner_rect.top())
}

#[cfg(test)]
mod drop_tests {
    #[test]
    fn physical_screen_position_is_converted_to_logical_window_coordinates() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 200.0), egui::vec2(800.0, 600.0));
        assert_eq!(super::screen_to_window(egui::pos2(225.0, 450.0), rect, 1.5), egui::pos2(50.0, 100.0));
    }
}

/// A project an app keeps in a space, for Canopy's sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub id: String,
    pub name: String,
    pub saved_at: u64,
    pub detail: String,
}

/// What an app did with files it was handed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Receipt {
    pub accepted: usize,
    pub skipped: Vec<String>,
    /// Why nothing was taken, when there is a reason worth saying ("Open a project first").
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpaceInfo {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
}

/// Where an app keeps its things this run.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// The space it runs in, or `None` when it runs on its own.
    pub space: Option<SpaceInfo>,
    /// Visible projects (`<space>\StreamCuts`, or `Documents\StreamCuts Projects` on its own).
    pub projects_dir: PathBuf,
    /// Private data (caches, recovery copies).
    pub data_dir: PathBuf,
    /// Where exports go (the space's Files, or `Documents\StreamCuts Exports` on its own).
    pub exports_dir: PathBuf,
}

/// What an app can ask of whoever shows it.
pub trait Host {
    /// A short message for the person ("Exported clip.mp4").
    fn toast(&mut self, text: String);
    /// A file the app just finished writing to its exports folder. Canopy offers to send it on to the other apps, and
    /// when its window isn't in front, shows a Windows notification.
    fn exported(&mut self, path: PathBuf);
    /// Work that began at `started` is done ("Added 12 captions"): a toast, and when it took a while
    /// ([`crate::LONG_WORK`]) and the window isn't in front, a Windows notification.
    fn done(&mut self, text: String, _started: Instant) {
        self.toast(text);
    }
    /// Something went wrong. Unlike a toast, which is gone in seconds, it stays up until it's dismissed, and it's a
    /// Windows notification too when the window isn't in front.
    fn error(&mut self, text: String) {
        self.toast(text);
    }
    /// Whether the app's pane has the keyboard: with two panes side by side, only the focused one takes shortcuts.
    fn focused(&self) -> bool {
        true
    }
    /// Opens one of another app's projects (`app` is its descriptor id, `document` an id its `documents` lists) next to
    /// this one, as Video Chat hands a Short to StreamCuts. False when there's no other app to open it in (running alone).
    fn open_in(&mut self, _app: &str, _document: &str) -> bool {
        false
    }
}

pub trait CanopyApp {
    /// Draws the app filling `ui`'s rectangle (a pane, or the whole window on its own).
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut dyn Host);
    /// Takes files from the space or from Explorer.
    fn receive(&mut self, files: Vec<SharedFile>, host: &mut dyn Host) -> Receipt;
    /// A drag delivered at a position in egui's window coordinates. Menu sends have no position.
    fn receive_at(&mut self, files: Vec<SharedFile>, _position: egui::Pos2, host: &mut dyn Host) -> Receipt {
        self.receive(files, host)
    }
    /// Opens one of the projects [`AppDescriptor::documents`] listed.
    fn open_document(&mut self, id: &str, host: &mut dyn Host);
    /// Keeps background work moving: takes in what has finished, starts what's next, saves what's due. It's called for
    /// every open app, shown or not, whenever Canopy wakes up, even while its window is minimized (so nothing may be
    /// drawn here). Work that ends on another thread wakes it with `ctx.request_repaint()`.
    fn tick(&mut self, _ctx: &egui::Context, _host: &mut dyn Host) {}
    /// The long work going on. Canopy lists it whatever app is in front, keeps an app open while it has any, and asks
    /// before closing on it. It's asked for often, so it has to be quick.
    fn jobs(&self) -> Vec<Job> {
        Vec::new()
    }
    /// Stops one of [`Self::jobs`], which then goes off the list once it has cleaned up after itself.
    fn stop_job(&mut self, _id: &str) {}
    /// Saves open work. Canopy calls it before switching spaces or closing.
    fn save(&mut self) -> Result<(), String>;
    /// What the window or tab should say about the open work (a project name), if anything.
    fn title(&self) -> String {
        String::new()
    }
}

/// Everything Canopy needs to know about an app before it opens.
pub struct AppDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub accent: Accent,
    pub initial: &'static str,
    /// The app's visible projects folder inside a space (`StreamCuts` → `<space>\StreamCuts`).
    pub folder: &'static str,
    /// The window icon for the app's own exe (PNG).
    pub icon_png: &'static [u8],
    pub accepts: fn(&SharedFile) -> bool,
    pub documents: fn(&Place) -> Vec<Document>,
    pub create: fn(Place, &egui::Context) -> Box<dyn CanopyApp>,
}

impl AppDescriptor {
    pub fn place_in_space(&self, space: &SpaceInfo) -> Place {
        let paths = SpacePaths::new(&space.dir);
        Place { space: Some(space.clone()), projects_dir: paths.projects(self.folder), data_dir: paths.app_data(self.id), exports_dir: paths.files() }
    }

    /// On its own an app keeps projects in Documents and private data in AppData, like any desktop app.
    /// `CANOPY_APP_HOME` puts all of it in one folder instead (tests, screenshots).
    pub fn standalone_place(&self) -> Place {
        let home = std::env::var_os("CANOPY_APP_HOME").map(PathBuf::from);
        let documents = home.clone().or_else(dirs::document_dir).unwrap_or_else(std::env::temp_dir);
        let data = home.or_else(dirs::data_dir).unwrap_or_else(std::env::temp_dir);
        Place {
            space: None,
            projects_dir: documents.join(format!("{} Projects", self.name)),
            data_dir: data.join(format!("{}-native", self.id)),
            exports_dir: documents.join(format!("{} Exports", self.name)),
        }
    }
}
