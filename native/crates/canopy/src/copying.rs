//! Copies files into a folder on a thread of its own, so the window never waits for a big one. How far it has got is in
//! the list of jobs, where it can be stopped.

use canopy_core::files::{CopyWatch, copy_into_watched};
use canopy_ui::Job;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

#[derive(Default)]
pub struct Copies {
    going: Vec<Copying>,
    made: u64,
}

struct Copying {
    id: String,
    title: String,
    dir: PathBuf,
    /// Bytes to copy in all.
    total: u64,
    files: usize,
    watch: Arc<CopyWatch>,
    started: Instant,
    /// The names they got in the folder, and what went wrong with the rest.
    result: Receiver<(Vec<String>, Vec<String>)>,
    said: fn(&[String]) -> String,
}

/// How copying some files went.
#[derive(Debug, PartialEq)]
pub struct Copied {
    /// The folder they went into, and the names they got there.
    pub dir: PathBuf,
    pub names: Vec<String>,
    /// What to say about the ones that got there.
    pub said: Option<String>,
    /// Which couldn't be copied, and why.
    pub problem: Option<String>,
    pub started: Instant,
}

impl Copies {
    /// Copies `files` into `dir`, under names that are free there. `said` turns the names they got into what to say
    /// afterwards ("Added 3 files to Files").
    pub fn start(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, dir: &Path, said: fn(&[String]) -> String) {
        if files.is_empty() {
            return;
        }
        let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let title = match files.as_slice() {
            [one] => format!("Copying {}", name(one)),
            more => format!("Copying {} files", more.len()),
        };
        let total = files.iter().filter_map(|path| std::fs::metadata(path).ok()).map(|meta| meta.len()).sum();
        let watch = Arc::new(CopyWatch::default());
        let (sender, result) = channel();
        self.made += 1;
        self.going.push(Copying {
            id: format!("copy-{}", self.made), title, dir: dir.to_owned(), total, files: files.len(), watch: watch.clone(),
            started: Instant::now(), result, said,
        });
        let (dir, ctx) = (dir.to_owned(), ctx.clone());
        std::thread::spawn(move || {
            let (mut names, mut problems) = (Vec::new(), Vec::new());
            for path in files {
                if watch.stopped() {
                    break;
                }
                match copy_into_watched(&dir, &path, &watch) {
                    Ok(name) => names.push(name),
                    Err(_) if watch.stopped() => break,
                    Err(error) => problems.push(format!("{} couldn't be copied: {error}", name(&path))),
                }
            }
            let _ = sender.send((names, problems));
            ctx.request_repaint();
        });
    }

    /// Takes the ones that are done.
    pub fn finished(&mut self) -> Vec<Copied> {
        let mut done = Vec::new();
        self.going.retain(|copying| {
            let (names, mut problems) = match copying.result.try_recv() {
                Ok(outcome) => outcome,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => (Vec::new(), vec![format!("{} stopped unexpectedly.", copying.title)]),
            };
            problems.truncate(8);
            done.push(Copied {
                dir: copying.dir.clone(),
                said: match (names.len(), copying.watch.stopped()) {
                    (0, true) => Some("Stopped copying".into()),
                    (n, true) if n < copying.files => Some(format!("Stopped copying: {n} of {} got there", copying.files)),
                    (0, false) => None,
                    _ => Some((copying.said)(&names)),
                },
                problem: (!problems.is_empty()).then(|| problems.join("\n")),
                started: copying.started,
                names,
            });
            false
        });
        done
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.going
            .iter()
            .map(|copying| Job {
                progress: (copying.total > 0).then(|| (copying.watch.copied() as f64 / copying.total as f64).min(1.0) as f32),
                ..Job::new(&copying.id, &copying.title, copying.started)
            })
            .collect()
    }

    /// Stops one of [`Self::jobs`]: the file it's on is dropped, and the ones before it stay.
    pub fn stop(&self, id: &str) {
        if let Some(copying) = self.going.iter().find(|copying| copying.id == id) {
            copying.watch.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("canopy-copying-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("from")).unwrap();
        dir
    }

    fn wait(copies: &mut Copies) -> Vec<Copied> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let done = copies.finished();
            if !done.is_empty() || Instant::now() > until {
                return done;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn files_are_copied_out_of_the_way_and_what_fails_is_named() {
        let dir = folder("mixed");
        let (a, b) = (dir.join("from").join("a.txt"), dir.join("from").join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let files = dir.join("Files");
        let mut copies = Copies::default();
        copies.start(&egui::Context::default(), Vec::new(), &files, |_| String::new());
        assert!(copies.jobs().is_empty(), "nothing to copy");
        copies.start(&egui::Context::default(), vec![a, dir.join("from"), b], &files, |names| format!("Added {}", names.join(" and ")));
        let jobs = copies.jobs();
        assert_eq!((jobs.len(), jobs[0].title.as_str(), jobs[0].stops), (1, "Copying 3 files", true));
        let done = wait(&mut copies);
        assert_eq!(
            done,
            [Copied {
                dir: files.clone(),
                said: Some("Added a.txt and b.txt".into()),
                problem: Some("from couldn't be copied: Only files can be added.".into()),
                started: jobs[0].started.unwrap(),
                names: vec!["a.txt".into(), "b.txt".into()],
            }]
        );
        assert!(copies.jobs().is_empty());
        assert!(files.join("a.txt").is_file() && files.join("b.txt").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stopping_drops_the_file_it_is_on() {
        let dir = folder("stopped");
        let big = dir.join("from").join("big.mp4");
        // Big enough that it can't be over before it's stopped.
        std::fs::File::create(&big).unwrap().set_len(2 * 1024 * 1024 * 1024).unwrap();
        let files = dir.join("Files");
        let mut copies = Copies::default();
        copies.start(&egui::Context::default(), vec![big], &files, |_| "Added it".into());
        assert_eq!(copies.jobs()[0].title, "Copying big.mp4");
        copies.stop("another one");
        assert!(copies.finished().is_empty());
        let job = copies.jobs().remove(0);
        copies.stop(&job.id);
        let stopped = Copied { dir: files.clone(), names: Vec::new(), said: Some("Stopped copying".into()), problem: None, started: job.started.unwrap() };
        assert_eq!(wait(&mut copies), [stopped]);
        // Stopped before it began, there isn't even a folder.
        assert_eq!(std::fs::read_dir(&files).map_or(0, |found| found.count()), 0, "nothing half done");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
