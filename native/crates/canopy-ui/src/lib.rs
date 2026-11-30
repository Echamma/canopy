//! Canopy Night for egui, and the interface every Canopy app implements.
//!
//! An app is a library with an [`AppDescriptor`]. Canopy shows it as a pane beside the other apps; [`run_standalone`]
//! opens it in its own window, which is what each app's own exe does.

mod app;
mod crash;
mod jobs;
mod notify;
mod paint;
mod popup;
pub mod reveal;
mod standalone;
mod theme;
mod widgets;

pub use app::*;
pub use canopy_core;
pub use crash::{drawing, log_crashes};
pub use jobs::*;
pub use notify::Notifier;
pub use eframe::{self, egui};
pub use paint::*;
pub use standalone::{run_standalone, show_window};
pub use theme::*;
pub use widgets::*;
