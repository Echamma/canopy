pub mod copying;
pub mod filemanager;
pub mod moodboard;
pub use canopy_ui::reveal;
pub mod videochat;

#[cfg(test)]
pub(crate) mod testing {
    /// A host that keeps what it's told.
    #[derive(Default)]
    pub struct Said {
        pub toasts: Vec<String>,
        pub done: Vec<String>,
        pub errors: Vec<String>,
    }

    impl canopy_ui::Host for Said {
        fn toast(&mut self, text: String) {
            self.toasts.push(text);
        }
        fn exported(&mut self, _: std::path::PathBuf) {}
        fn done(&mut self, text: String, _: std::time::Instant) {
            self.done.push(text);
        }
        fn error(&mut self, text: String) {
            self.errors.push(text);
        }
    }
}
