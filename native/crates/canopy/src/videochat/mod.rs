//! Video Chat in Canopy: talk to an AI producer about a long video (a 12-hour Twitch VOD), get a plan of Shorts and
//! chapters, review them on the video, caption and render them, or hand any Short to StreamCuts as an editable cut of
//! the whole video (right-click it). The pane is native; the work (downloads, transcription, AI plans, rendering) runs
//! in Video Chat's Node engine, which Canopy starts and stops (see `engine`). Projects are the engine's, the same ones
//! the web page shows.

pub mod engine;
pub mod handoff;
pub mod model;
mod player;
mod view;

use crate::copying::Copies;
use canopy_ui::{Accent, AppDescriptor, CanopyApp, Document, Host, Job, Place, Receipt, SharedFile};
use canopy_ui::canopy_core::files::Kind;
use model::{Download, Line, Message, Plan, Renders, Segment, Settings, Summary, Transcription};
use player::Player;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use streamcuts::project::Media;

pub const DESCRIPTOR: AppDescriptor = AppDescriptor {
    id: "videochat",
    name: "Video Chat",
    description: "Find Shorts in long videos with an AI producer",
    accent: Accent::Moss,
    initial: "VC",
    folder: "Video Chat",
    icon_png: include_bytes!("../../../../../assets/canopy.png"),
    accepts,
    documents,
    create,
};

fn accepts(file: &SharedFile) -> bool {
    file.kind == Kind::Video
}

/// Video Chat's projects live in its engine, the same in every space, so the sidebar doesn't list them.
fn documents(_: &Place) -> Vec<Document> {
    Vec::new()
}

fn create(place: Place, ctx: &egui::Context) -> Box<dyn CanopyApp> {
    Box::new(VideoChat::new(place, ctx))
}

/// Stops the engine Canopy started, unless it's busy (call on the way out).
pub fn shutdown() {
    engine::shutdown();
}

/// Minutes east of UTC, in seconds: local times for scheduled downloads.
#[cfg(windows)]
pub fn local_offset_seconds() -> i64 {
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        _rest: [u8; 168],
    }
    unsafe extern "system" {
        fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
    }
    let mut info = TimeZoneInformation { bias: 0, _rest: [0; 168] };
    // SAFETY: GetTimeZoneInformation fills a TIME_ZONE_INFORMATION (172 bytes) we own.
    let kind = unsafe { GetTimeZoneInformation(&mut info) };
    let daylight = i32::from_le_bytes([info._rest[164], info._rest[165], info._rest[166], info._rest[167]]);
    -((info.bias + if kind == 2 { daylight } else { 0 }) as i64) * 60
}

#[cfg(not(windows))]
pub fn local_offset_seconds() -> i64 {
    0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngineState {
    Checking,
    Starting,
    Running,
    /// No Video Chat folder found: the pane asks where it is.
    Missing,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Producer,
    Clips,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Short,
    Chapter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Selected {
    kind: ClipKind,
    index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Now,
    Later,
    Queue,
}

struct DownloadForm {
    url: String,
    quality: String,
    browser: String,
    when: When,
    at: String,
}

/// What a background call brought back.
enum Reply {
    Health(bool),
    Projects(Result<Vec<Summary>, String>),
    Downloads(Result<Vec<Download>, String>),
    Folder(Result<Value, String>),
    Models(Value),
    Codex(Value),
    Opened { task: u64, job: String, result: Result<(Summary, Value), String> },
    Probed { job: String, result: Result<Media, String> },
    Transcript { job: String, since: usize, result: Result<Transcription, String> },
    Chat { task: u64, job: String, result: Result<String, String> },
    Planned { job: String, started: Instant, settings: Settings, result: Result<Plan, String> },
    Captions { job: String, span: (f64, f64), result: Result<Vec<Line>, String> },
    /// Captions are over: how many Shorts got theirs.
    Captioned { task: u64, made: usize },
    Rendered { task: u64, job: String, result: Result<Renders, String> },
    Imported { task: u64, name: String, result: Result<String, String> },
    /// A download or project change finished: refresh lists, say `done` (or the error). `open` opens the project it made.
    Changed { done: String, result: Result<Value, String>, open: bool, work: Work },
    Saved { job: String, result: Result<(), String> },
}

/// What a change was part of, if it took a while.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Work {
    Quick,
    Task(u64),
    /// Work that isn't on the list any more, and when it began.
    Since(Instant),
}

/// Something the engine is doing for this pane, shown in its status line. What isn't over in a moment (`lasting`) is in
/// Canopy's list of jobs too: the engine can't stop it, and closing Canopy would lose what it makes.
struct Task {
    id: u64,
    what: String,
    /// The project it's for.
    project: String,
    step: Step,
    started: Instant,
    lasting: bool,
}

/// What a task is doing now, and how far along it is, when its thread says.
type Step = Arc<Mutex<(String, Option<f32>)>>;

/// A clip plan being made, and what it's doing now.
#[derive(Debug, Clone)]
struct Planning {
    step: String,
    started: Instant,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The project open in the pane.
struct Open {
    job: String,
    name: String,
    size: u64,
    duration: f64,
    /// The whole saved state, so fields this pane doesn't know survive a save.
    state: Value,
    messages: Vec<Message>,
    plan: Option<Plan>,
    rendered: Option<Renders>,
    settings: Settings,
    transcript: Vec<Segment>,
    transcription: Option<Transcription>,
    polled_at: Instant,
    source: Option<Media>,
    source_error: Option<String>,
    player: Option<Player>,
    selected: Option<Selected>,
    undo: Vec<Plan>,
    redo: Vec<Plan>,
    dirty_at: Option<Instant>,
    /// The clip map's window on the video, in seconds.
    view: (f64, f64),
    /// Drawing layout regions on the picture: where a drag began, and the box drawn.
    layout_edit: Option<LayoutEdit>,
    caption_drafts: HashMap<usize, String>,
}

#[derive(Default)]
struct LayoutEdit {
    from: Option<egui::Pos2>,
    draft: Option<model::Region>,
}

pub struct VideoChat {
    place: Place,
    ctx: egui::Context,
    folder: Option<PathBuf>,
    engine: EngineState,
    engine_error: String,
    started_at: Instant,
    replies: Receiver<Reply>,
    sender: Sender<Reply>,
    /// Calls in flight that shouldn't be doubled (polls).
    pending: HashSet<&'static str>,
    projects: Vec<Summary>,
    projects_at: Instant,
    project_search: String,
    downloads: Vec<Download>,
    downloads_at: Instant,
    all_downloads: bool,
    form: DownloadForm,
    download_folder: Option<(String, String, bool)>,
    gemini_models: Option<(String, Vec<(String, String)>)>,
    codex: Option<Value>,
    open: Option<Open>,
    /// Clip plans running in the background, by project.
    planning: Arc<Mutex<HashMap<String, Planning>>>,
    /// The rest of what the engine is doing for this pane, oldest first, and the last one's number.
    tasks: Vec<Task>,
    last_task: u64,
    /// Downloads and transcripts going on, by job: when they were first seen, and how far along they were.
    seen: HashMap<String, (Instant, f32)>,
    copies: Copies,
    /// When the pane was last drawn: out of sight, it looks at the engine less.
    drawn_at: Instant,
    /// What to do about what was just asked for, at the top of the pane until the next try.
    error: Option<String>,
    tab: Tab,
    prompt: String,
    rename: Option<(String, String)>,
    confirm: Option<Confirm>,
    transcript_query: String,
    show_library: bool,
    toasts: Vec<String>,
    /// Work that's done (and when it began) and what went wrong, for the host.
    done: Vec<(String, Instant)>,
    errors: Vec<String>,
    /// Saving didn't work last time, which has been said.
    unsaved: bool,
    /// Files sent before the engine was up.
    waiting_imports: Vec<PathBuf>,
}

enum Confirm {
    DeleteProject(Summary),
    DeleteDownload(Download),
}

impl VideoChat {
    pub fn new(place: Place, ctx: &egui::Context) -> Self {
        let mut app = Self::unstarted(place, ctx);
        app.check_engine();
        app
    }

    /// Video Chat before it looks for its engine (and starts one if there's none).
    fn unstarted(place: Place, ctx: &egui::Context) -> Self {
        let (sender, replies) = channel();
        let long_ago = Instant::now() - Duration::from_secs(600);
        Self {
            place,
            ctx: ctx.clone(),
            folder: engine::folder(),
            engine: EngineState::Checking,
            engine_error: String::new(),
            started_at: Instant::now(),
            replies,
            sender,
            pending: HashSet::new(),
            projects: Vec::new(),
            projects_at: long_ago,
            project_search: String::new(),
            downloads: Vec::new(),
            downloads_at: long_ago,
            all_downloads: false,
            form: DownloadForm { url: String::new(), quality: "720".into(), browser: "zen".into(), when: When::Now, at: model::tomorrow_at_one() },
            download_folder: None,
            gemini_models: None,
            codex: None,
            open: None,
            planning: Arc::new(Mutex::new(HashMap::new())),
            tasks: Vec::new(),
            last_task: 0,
            seen: HashMap::new(),
            copies: Copies::default(),
            drawn_at: long_ago,
            error: None,
            tab: Tab::Producer,
            prompt: String::new(),
            rename: None,
            confirm: None,
            transcript_query: String::new(),
            show_library: true,
            toasts: Vec::new(),
            done: Vec::new(),
            errors: Vec::new(),
            unsaved: false,
            waiting_imports: Vec::new(),
        }
    }

    /// Starts a task on the open project (see [`Task`]): its number, for [`Self::end`], and where its thread says how
    /// it's going.
    fn begin(&mut self, what: impl Into<String>, lasting: bool) -> (u64, Step) {
        let step = Step::default();
        self.last_task += 1;
        let project = self.open.as_ref().map(|open| open.name.clone()).unwrap_or_default();
        self.tasks.push(Task { id: self.last_task, what: what.into(), project, step: step.clone(), started: Instant::now(), lasting });
        (self.last_task, step)
    }

    /// A task is over. Returns when it began.
    fn end(&mut self, id: u64) -> Instant {
        match self.tasks.iter().position(|task| task.id == id) {
            Some(at) => self.tasks.remove(at).started,
            None => Instant::now(),
        }
    }

    /// What's going on, for the status line, if anything is. What needs the open project waits for it.
    fn busy(&self) -> Option<String> {
        let task = self.tasks.first()?;
        Some(lock(&task.step).0.clone()).filter(|step| !step.is_empty()).or_else(|| Some(task.what.clone()))
    }

    fn project_name(&self, job: &str) -> String {
        self.projects.iter().find(|p| p.job_id == job).map(|p| model::without_extension(&p.name).to_owned()).unwrap_or_default()
    }

    /// When a job was first seen, and how far along it was.
    fn first_seen(&self, job: &str) -> (Instant, f32) {
        self.seen.get(job).copied().unwrap_or_else(|| (Instant::now(), 0.0))
    }

    /// Notes the downloads and transcripts that are new since the last look, and forgets those that are over.
    fn look(&mut self) {
        let downloads = self.downloads.iter().filter(|d| d.status == "downloading").map(|d| (download_job(d), (d.percent / 100.0) as f32));
        let transcripts = self.projects.iter().filter(|p| p.transcription.state == "running").map(|p| (transcript_job(p), p.transcription.fraction().unwrap_or(0.0)));
        let going: HashMap<String, f32> = downloads.chain(transcripts).collect();
        self.seen.retain(|job, _| going.contains_key(job));
        for (job, progress) in going {
            self.seen.entry(job).or_insert_with(|| (Instant::now(), progress));
        }
    }

    /// Runs `call` on a thread of its own and hands its reply to the next frame.
    fn spawn(&self, call: impl FnOnce() -> Reply + Send + 'static) {
        let (sender, ctx) = (self.sender.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(call());
            ctx.request_repaint();
        });
    }

    fn check_engine(&mut self) {
        self.engine = EngineState::Checking;
        self.spawn(|| Reply::Health(engine::healthy()));
    }

    fn start_engine(&mut self) {
        let Some(folder) = self.folder.clone() else {
            self.engine = EngineState::Missing;
            return;
        };
        match engine::start(&folder, &self.place.data_dir.join("engine.log")) {
            Ok(()) => {
                self.engine = EngineState::Starting;
                self.started_at = Instant::now();
            }
            Err(error) => {
                self.engine = EngineState::Failed;
                self.engine_error = error;
            }
        }
    }

    fn engine_ready(&mut self) {
        self.engine = EngineState::Running;
        self.refresh_projects();
        self.refresh_downloads();
        self.spawn(|| Reply::Folder(engine::request("GET", "/api/twitch/folder", None, Some(Duration::from_secs(10)))));
        self.spawn(|| Reply::Models(engine::request("GET", "/api/boss/models", None, Some(Duration::from_secs(20))).unwrap_or_default()));
        self.spawn(|| Reply::Codex(engine::request("GET", "/api/boss/codex", None, Some(Duration::from_secs(20))).unwrap_or_default()));
        for path in std::mem::take(&mut self.waiting_imports) {
            self.import(path);
        }
    }

    fn refresh_projects(&mut self) {
        if !self.pending.insert("projects") {
            return;
        }
        self.projects_at = Instant::now();
        self.spawn(|| {
            Reply::Projects(
                engine::request("GET", "/api/boss/projects", None, Some(Duration::from_secs(30)))
                    .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())),
            )
        });
    }

    fn refresh_downloads(&mut self) {
        if !self.pending.insert("downloads") {
            return;
        }
        self.downloads_at = Instant::now();
        self.spawn(|| {
            Reply::Downloads(
                engine::request("GET", "/api/twitch/downloads", None, Some(Duration::from_secs(15)))
                    .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())),
            )
        });
    }

    /// Opens a project: its saved state, its transcript so far, and its source in the player.
    fn open_project(&mut self, job: &str) {
        if let Err(error) = self.save_now() {
            self.errors.push(format!("The project you have open couldn't be saved, so it's still open: {error}"));
            return;
        }
        let job = job.to_owned();
        let (task, _) = self.begin("Opening the project", false);
        self.spawn(move || {
            let result = engine::request("GET", &format!("/api/boss/jobs/{}/state", engine::encode(&job)), None, Some(Duration::from_secs(30)))
                .and_then(|v| {
                    let meta: Summary = serde_json::from_value(v.get("meta").cloned().unwrap_or_default()).map_err(|e| e.to_string())?;
                    Ok((meta, v.get("state").cloned().unwrap_or(Value::Null)))
                });
            Reply::Opened { task, job, result }
        });
    }

    fn poll_transcript(&mut self) {
        let Some(open) = &mut self.open else { return };
        if !self.pending.insert("transcript") {
            return;
        }
        open.polled_at = Instant::now();
        let (job, since) = (open.job.clone(), open.transcript.len());
        self.spawn(move || {
            let result = engine::request("GET", &format!("/api/boss/jobs/{}/transcription?since={since}", engine::encode(&job)), None, Some(Duration::from_secs(30)))
                .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()));
            Reply::Transcript { job, since, result }
        });
    }

    /// Asks the engine to transcribe the open project (or carry on where it stopped).
    fn start_transcription(&mut self) {
        let Some(open) = &self.open else { return };
        let body = json!({"jobId": open.job, "device": open.settings.transcription_device, "model": open.settings.transcription_model});
        self.spawn(move || Reply::Changed {
            done: "Transcription started".into(),
            result: engine::request("POST", "/api/boss/transcribe", Some(&body), Some(Duration::from_secs(120))),
            open: false,
            work: Work::Quick,
        });
        if let Some(open) = &mut self.open {
            open.polled_at = Instant::now() - Duration::from_secs(10);
        }
    }

    /// Imports a video from this PC as a new project (linked, not copied, on the same drive).
    fn import(&mut self, path: PathBuf) {
        if self.engine != EngineState::Running {
            self.waiting_imports.push(path);
            self.toasts.push("Video Chat starts its engine first, then imports it".into());
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (task, _) = self.begin(format!("Importing {name}"), true);
        if let Some(task) = self.tasks.last_mut() {
            // It isn't about the project that's open.
            task.project.clear();
        }
        self.spawn(move || {
            let result = engine::request("POST", "/api/boss/import-file", Some(&json!({"path": path})), Some(Duration::from_secs(600)))
                .and_then(|v| v.get("jobId").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| "The engine made no project.".to_string()));
            Reply::Imported { task, name, result }
        });
    }

    /// A download, project or other change: runs `method path body`, then says `done` and refreshes the lists.
    fn change(&mut self, method: &'static str, path: String, body: Option<Value>, done: impl Into<String>) {
        let done = done.into();
        self.spawn(move || Reply::Changed {
            result: engine::request(method, &path, body.as_ref(), Some(Duration::from_secs(60))),
            done,
            open: false,
            work: Work::Quick,
        });
    }

    // ---- The open project ----

    fn mark_dirty(&mut self) {
        if let Some(open) = &mut self.open {
            open.dirty_at = Some(Instant::now());
        }
    }

    /// Records the plan before an edit, for Ctrl+Z.
    fn remember(&mut self) {
        if let Some(open) = &mut self.open {
            if let Some(plan) = &open.plan {
                open.undo.push(plan.clone());
                if open.undo.len() > 100 {
                    open.undo.remove(0);
                }
                open.redo.clear();
            }
        }
    }

    fn undo(&mut self, back: bool) {
        let Some(open) = &mut self.open else { return };
        let (from, to) = if back { (&mut open.undo, &mut open.redo) } else { (&mut open.redo, &mut open.undo) };
        if let Some(plan) = from.pop() {
            if let Some(current) = open.plan.replace(plan) {
                to.push(current);
            }
            open.selected = None;
            open.caption_drafts.clear();
            open.dirty_at = Some(Instant::now());
        }
    }

    /// The saved state with this pane's parts written over it.
    fn state_body(open: &Open) -> Value {
        let mut state = match &open.state {
            Value::Object(map) => map.clone(),
            _ => serde_json::Map::new(),
        };
        state.insert("messages".into(), serde_json::to_value(&open.messages).unwrap_or_default());
        state.insert("plan".into(), serde_json::to_value(&open.plan).unwrap_or_default());
        state.insert("rendered".into(), serde_json::to_value(&open.rendered).unwrap_or_default());
        state.insert("settings".into(), serde_json::to_value(&open.settings).unwrap_or_default());
        state.remove("savedAt");
        Value::Object(state)
    }

    fn save_soon(&mut self) {
        let Some(open) = &mut self.open else { return };
        if !open.dirty_at.is_some_and(|at| at.elapsed() > Duration::from_millis(900)) {
            return;
        }
        open.dirty_at = None;
        let body = Self::state_body(open);
        open.state = body.clone();
        let job = open.job.clone();
        self.spawn(move || Reply::Saved {
            result: engine::request("PUT", &format!("/api/boss/jobs/{}/state", engine::encode(&job)), Some(&body), Some(Duration::from_secs(30))).map(|_| ()),
            job,
        });
    }

    /// Saves now, waiting for it (switching projects, closing).
    fn save_now(&mut self) -> Result<(), String> {
        let Some(open) = &mut self.open else { return Ok(()) };
        if open.dirty_at.take().is_none() {
            return Ok(());
        }
        let body = Self::state_body(open);
        open.state = body.clone();
        let saved = engine::request("PUT", &format!("/api/boss/jobs/{}/state", engine::encode(&open.job)), Some(&body), Some(Duration::from_secs(10))).map(|_| ());
        if saved.is_err() {
            open.dirty_at = Some(Instant::now());
        }
        saved
    }

    fn selected_clip(&self) -> Option<&model::Clip> {
        let open = self.open.as_ref()?;
        let (plan, selected) = (open.plan.as_ref()?, open.selected?);
        match selected.kind {
            ClipKind::Short => plan.shorts.get(selected.index),
            ClipKind::Chapter => plan.longer_segments.get(selected.index),
        }
    }

    fn selected_clip_mut(&mut self) -> Option<&mut model::Clip> {
        let open = self.open.as_mut()?;
        let selected = open.selected?;
        let plan = open.plan.as_mut()?;
        match selected.kind {
            ClipKind::Short => plan.shorts.get_mut(selected.index),
            ClipKind::Chapter => plan.longer_segments.get_mut(selected.index),
        }
    }

    fn select(&mut self, kind: ClipKind, index: usize) {
        let Some(open) = &mut self.open else { return };
        open.selected = Some(Selected { kind, index });
        open.caption_drafts.clear();
        let start = self.selected_clip().map(|c| c.start_seconds);
        if let (Some(start), Some(open)) = (start, &mut self.open) {
            if let Some(player) = &mut open.player {
                player.seek(start);
            }
            // Keep it in view on the clip map.
            let (from, to) = open.view;
            if start < from || start > to {
                let width = to - from;
                open.view = ((start - width * 0.2).max(0.0), (start - width * 0.2).max(0.0) + width);
            }
        }
    }

    fn seek(&mut self, t: f64) {
        if let Some(player) = self.open.as_mut().and_then(|o| o.player.as_mut()) {
            player.seek(t);
        }
    }

    fn playhead(&self) -> f64 {
        self.open.as_ref().and_then(|o| o.player.as_ref()).map_or(0.0, |p| p.playhead)
    }

    /// Chat with the AI about the video: starts transcription if needed, waits for the first part, then asks.
    fn send_chat(&mut self) {
        let text = self.prompt.trim().to_owned();
        let Some(open) = &mut self.open else { return };
        if text.is_empty() || !self.tasks.is_empty() {
            return;
        }
        open.messages.push(Message { role: "user".into(), content: text });
        open.dirty_at = Some(Instant::now());
        self.prompt.clear();
        self.error = None;
        let (job, duration, settings, messages) = (open.job.clone(), open.duration, open.settings.clone(), open.messages.clone());
        let transcribed = open.transcription.as_ref().is_some_and(|t| t.active() || t.state == "done");
        let (task, step) = self.begin(format!("Asking {} about your video", settings.ai_name()), true);
        self.spawn(move || {
            let result = (|| {
                let segments = wait_for_transcript(&job, &settings, transcribed, false, |text| lock(&step).0 = text.to_owned())?;
                lock(&step).0.clear();
                let mut body = json!({"jobId": job, "durationSeconds": duration, "segments": segments.0, "coveredSeconds": segments.1.max(1.0), "messages": messages});
                body.as_object_mut().unwrap().extend(settings.ai());
                let reply = engine::request("POST", "/api/boss/chat", Some(&body), None)?;
                reply.get("message").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| "The AI gave no answer.".to_string())
            })();
            Reply::Chat { task, job, result }
        });
    }

    /// Builds a clip plan in the background from the chat's directions. It waits for the whole transcript, and saves
    /// into its project even if another one is open by then.
    fn make_plan(&mut self) {
        let Some(open) = &self.open else { return };
        let mut directions: Vec<String> = open.messages.iter().filter(|m| m.role == "user").map(|m| m.content.clone()).collect();
        directions = directions.split_off(directions.len().saturating_sub(4));
        if !self.prompt.trim().is_empty() {
            directions.push(self.prompt.trim().to_owned());
        }
        if directions.is_empty() {
            self.error = Some(format!("Tell {} what you want to make first.", open.settings.ai_name()));
            return;
        }
        if !open.settings.include_longer_videos && !open.settings.include_shorts {
            self.error = Some("Choose Shorts, chapters or both in Settings.".into());
            return;
        }
        let job = open.job.clone();
        if lock(&self.planning).contains_key(&job) {
            return;
        }
        let (duration, settings) = (open.duration, open.settings.clone());
        let transcribed = open.transcription.as_ref().is_some_and(|t| t.active() || t.state == "done");
        self.prompt.clear();
        self.error = None;
        let started = Instant::now();
        lock(&self.planning).insert(job.clone(), Planning { step: "Getting ready to plan".into(), started });
        let planning = self.planning.clone();
        let prompt = directions.join("\n");
        self.spawn(move || {
            let set = |text: &str| {
                if let Some(plan) = lock(&planning).get_mut(&job) {
                    plan.step = text.to_owned();
                }
            };
            let result = (|| {
                let (segments, _) = wait_for_transcript(&job, &settings, transcribed, true, set)?;
                set("Building the clip plan");
                let mut body = json!({
                    "jobId": job, "prompt": prompt, "segments": segments, "durationSeconds": duration,
                    "coveredSeconds": duration, "settings": settings.planning(),
                });
                body.as_object_mut().unwrap().extend(settings.ai());
                let plan = engine::request("POST", "/api/boss/plan-cuts", Some(&body), None)?;
                serde_json::from_value::<Plan>(plan).map_err(|e| e.to_string())
            })();
            lock(&planning).remove(&job);
            Reply::Planned { job, started, settings, result }
        });
    }

    /// Captions for Shorts (by index) from their audio, one after another.
    fn make_captions(&mut self, indexes: Vec<usize>) {
        let Some(open) = &self.open else { return };
        let Some(plan) = &open.plan else { return };
        let spans: Vec<(f64, f64)> = indexes.iter().filter_map(|&i| plan.shorts.get(i)).map(|s| (s.start_seconds, s.end_seconds)).collect();
        if spans.is_empty() {
            return;
        }
        let (job, words) = (open.job.clone(), open.settings.caption_style.words_per_line);
        let count = spans.len();
        let (task, step) = self.begin(if count > 1 { format!("Making captions for {count} Shorts") } else { "Making captions".into() }, true);
        let (sender, ctx) = (self.sender.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut made = 0;
            for (n, span) in spans.into_iter().enumerate() {
                if count > 1 {
                    *lock(&step) = (format!("Captions for Short {} of {count}", n + 1), Some(n as f32 / count as f32));
                    ctx.request_repaint();
                }
                let body = json!({"startSeconds": span.0, "endSeconds": span.1, "wordsPerLine": words});
                let result = engine::request("POST", &format!("/api/boss/jobs/{}/captions", engine::encode(&job)), Some(&body), None)
                    .and_then(|v| serde_json::from_value::<Vec<Line>>(v.get("lines").cloned().unwrap_or_default()).map_err(|e| e.to_string()));
                let failed = result.is_err();
                let _ = sender.send(Reply::Captions { job: job.clone(), span, result });
                ctx.request_repaint();
                if failed {
                    break;
                }
                made += 1;
            }
            let _ = sender.send(Reply::Captioned { task, made });
            ctx.request_repaint();
        });
    }

    fn render(&mut self) {
        let Some(open) = &self.open else { return };
        let Some(plan) = &open.plan else { return };
        let settings = &open.settings;
        let longer: &[model::Clip] = if settings.include_longer_videos { &plan.longer_segments } else { &[] };
        let shorts: &[model::Clip] = if settings.include_shorts { &plan.shorts } else { &[] };
        if longer.is_empty() && shorts.is_empty() {
            self.error = Some("Keep at least one clip before rendering.".into());
            return;
        }
        let body = json!({
            "jobId": open.job,
            "longerSegments": longer,
            "shorts": shorts.iter().map(|s| {
                let mut s = serde_json::to_value(s).unwrap_or_default();
                if s.get("description").is_none_or(Value::is_null) { s["description"] = "".into(); }
                s
            }).collect::<Vec<_>>(),
            "pauseRemoval": {"mode": settings.pause_removal, "minPauseSeconds": settings.min_pause_seconds},
            "shortLayout": settings.short_layout,
            "captionStyle": settings.caption_style,
        });
        let job = open.job.clone();
        let (task, _) = self.begin(format!("Rendering {} clips", longer.len() + shorts.len()), true);
        self.error = None;
        self.spawn(move || Reply::Rendered {
            task,
            result: engine::request("POST", "/api/boss/render", Some(&body), None).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())),
            job,
        });
    }

    /// Hands Short `index` to StreamCuts: the edit made from it before, or a new one (`fresh` always makes one).
    fn edit_in_streamcuts(&mut self, index: usize, fresh: bool, host: &mut dyn Host) {
        let Some(open) = &self.open else { return };
        let Some(short) = open.plan.as_ref().and_then(|p| p.shorts.get(index)).cloned() else { return };
        let Some(source) = open.source.clone() else {
            host.toast("Still reading the video; try again in a moment".into());
            return;
        };
        let streamcuts = &streamcuts::DESCRIPTOR;
        let place = match &self.place.space {
            Some(space) => streamcuts.place_in_space(space),
            None => streamcuts.standalone_place(),
        };
        let origin = handoff::origin(&open.job, &short);
        let existing = (!fresh).then(|| handoff::existing(&place.projects_dir, &origin)).flatten();
        let reused = existing.is_some();
        let document = match existing {
            Some(id) => id,
            None => {
                let style = &open.settings.caption_style;
                let size = (style.font_size as f32 / model::SHORT_H / 1.385).max(0.015);
                let mut project = handoff::short_project(&open.job, &source, &short, &open.settings.short_layout, style.uppercase, size, style.position_y);
                match handoff::save(&place.projects_dir, &mut project) {
                    Ok(id) => id,
                    Err(error) => {
                        host.error(format!("Couldn't make the StreamCuts project: {error}"));
                        return;
                    }
                }
            }
        };
        let title = if short.title.is_empty() { "the Short".to_owned() } else { format!("\u{201c}{}\u{201d}", short.title) };
        if host.open_in(streamcuts.id, &document) {
            host.toast(if reused {
                format!("Opened your StreamCuts edit of {title}")
            } else {
                format!("{title} is in StreamCuts: drag its edges, or Clip > Show more of the video, to grow it")
            });
        } else {
            // On its own: StreamCuts opens the project from its own exe, next to this one.
            let file = place.projects_dir.join(&document);
            let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("StreamCuts.exe")));
            match exe.filter(|e| e.is_file()).map(|e| std::process::Command::new(e).arg(&file).spawn()) {
                Some(Ok(_)) => host.toast(format!("Opening {title} in StreamCuts")),
                _ => host.toast(format!("Saved {title} for StreamCuts: {}", file.display())),
            }
        }
    }

    // ---- Replies ----

    fn take_replies(&mut self) {
        while let Ok(reply) = self.replies.try_recv() {
            self.apply(reply);
        }
        if let Some(note) = self.open.as_mut().and_then(|o| o.player.as_mut()).and_then(|p| p.note.take()) {
            self.toasts.push(note);
        }
    }

    fn apply(&mut self, reply: Reply) {
        match reply {
            Reply::Health(true) => self.engine_ready(),
            Reply::Health(false) => match self.engine {
                EngineState::Starting if self.started_at.elapsed() < Duration::from_secs(90) => {
                    let ctx = self.ctx.clone();
                    let sender = self.sender.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(800));
                        let _ = sender.send(Reply::Health(engine::healthy()));
                        ctx.request_repaint();
                    });
                }
                EngineState::Starting => {
                    self.engine = EngineState::Failed;
                    self.engine_error = format!("It didn't answer within 90 seconds. Its log: {}", self.place.data_dir.join("engine.log").display());
                }
                _ => self.start_engine_then_wait(),
            },
            Reply::Projects(result) => {
                self.pending.remove("projects");
                if let Ok(projects) = result {
                    for now in &projects {
                        let going = self.projects.iter().any(|p| p.job_id == now.job_id && p.transcription.active());
                        let name = model::without_extension(&now.name);
                        match now.transcription.state.as_str() {
                            "done" if going => self.done.push((format!("Transcribed {name}"), self.first_seen(&transcript_job(now)).0)),
                            "error" if going => self.errors.push(format!("Transcribing {name} stopped. Open it to see why, and to resume it.")),
                            _ => {}
                        }
                    }
                    self.projects = projects;
                    self.look();
                }
            }
            Reply::Downloads(result) => {
                self.pending.remove("downloads");
                if let Ok(downloads) = result {
                    for now in &downloads {
                        let going = self.downloads.iter().any(|d| d.key == now.key && (d.status == "downloading" || d.waiting()));
                        match now.status.as_str() {
                            "done" if going => self.done.push((format!("Downloaded {}", now.name()), self.first_seen(&download_job(now)).0)),
                            "error" if going => {
                                let why = now.error.as_ref().map(|error| format!(": {error}")).unwrap_or_default();
                                self.errors.push(format!("Downloading {} stopped{why}", now.name()));
                            }
                            _ => {}
                        }
                    }
                    self.downloads = downloads;
                    self.look();
                }
            }
            Reply::Folder(Ok(value)) => {
                let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
                self.download_folder = Some((text("folder"), text("defaultFolder"), value.get("sameDriveAsProjects").and_then(Value::as_bool).unwrap_or(true)));
            }
            Reply::Folder(Err(error)) => self.error = Some(error),
            Reply::Models(value) => {
                let models = value.get("models").and_then(Value::as_array).map(|models| {
                    models
                        .iter()
                        .filter_map(|m| Some((m.get("id")?.as_str()?.to_owned(), m.get("displayName").and_then(Value::as_str).unwrap_or_default().to_owned())))
                        .collect()
                });
                if let Some(models) = models {
                    self.gemini_models = Some((value.get("default").and_then(Value::as_str).unwrap_or_default().to_owned(), models));
                }
            }
            Reply::Codex(value) => self.codex = (!value.is_null()).then_some(value),
            Reply::Opened { task, job, result } => {
                self.end(task);
                match result {
                    Ok((meta, state)) => self.opened(job, meta, state),
                    Err(error) => self.errors.push(format!("That project couldn't be opened: {error}")),
                }
            }
            Reply::Probed { job, result } => {
                let ctx = self.ctx.clone();
                if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                    match result {
                        Ok(media) => {
                            open.player = Some(Player::new(&ctx, &media));
                            if open.duration <= 0.0 {
                                open.duration = media.duration;
                            }
                            open.source = Some(media);
                        }
                        Err(error) => open.source_error = Some(error),
                    }
                }
            }
            Reply::Transcript { job, since, result } => {
                self.pending.remove("transcript");
                if let (Some(open), Ok(mut status)) = (self.open.as_mut().filter(|o| o.job == job), result) {
                    if open.transcript.len() == since {
                        open.transcript.append(&mut status.segments);
                    }
                    open.transcription = Some(status);
                }
            }
            Reply::Chat { task, job, result } => {
                let started = self.end(task);
                match result {
                    Ok(answer) => {
                        if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                            open.messages.push(Message { role: "assistant".into(), content: answer });
                            open.dirty_at = Some(Instant::now());
                            // Someone looking at the chat sees the answer.
                            if self.drawn_at.elapsed() > SHOWN || !self.ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
                                self.done.push((format!("{} answered about {}", open.settings.ai_name(), open.name), started));
                            }
                        }
                        self.refresh_codex_if_used();
                    }
                    Err(error) => self.errors.push(format!("Your question wasn't answered: {error}")),
                }
            }
            Reply::Planned { job, started, settings, result } => match result {
                Ok(plan) => {
                    self.refresh_codex_if_used();
                    if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                        if let Some(old) = open.plan.take() {
                            open.undo.push(old);
                        }
                        let first = if !plan.shorts.is_empty() { Some(Selected { kind: ClipKind::Short, index: 0 }) } else if !plan.longer_segments.is_empty() { Some(Selected { kind: ClipKind::Chapter, index: 0 }) } else { None };
                        open.plan = Some(plan);
                        open.rendered = None;
                        open.dirty_at = Some(Instant::now());
                        self.tab = Tab::Clips;
                        if let Some(first) = first {
                            self.select(first.kind, first.index);
                        }
                        self.done.push(("Your clip plan is ready".into(), started));
                    } else {
                        // Another project is open: the plan goes into its own project.
                        let name = self.project_name(&job);
                        self.spawn(move || {
                            let path = format!("/api/boss/jobs/{}/state", engine::encode(&job));
                            let result = engine::request("GET", &path, None, Some(Duration::from_secs(30))).and_then(|v| {
                                let mut state = v.get("state").cloned().filter(Value::is_object).unwrap_or_else(|| json!({"messages": [], "settings": settings}));
                                state["plan"] = serde_json::to_value(&plan).unwrap_or_default();
                                state["rendered"] = Value::Null;
                                engine::request("PUT", &path, Some(&state), Some(Duration::from_secs(30)))
                            });
                            Reply::Changed { done: format!("The clip plan for {name} is ready"), result, open: false, work: Work::Since(started) }
                        });
                    }
                }
                Err(error) => self.errors.push(format!("The clip plan for {} couldn't be made: {error}", self.project_name(&job))),
            },
            Reply::Captions { job, span, result } => match result {
                Ok(lines) => {
                    if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                        if let Some(short) = open.plan.as_mut().and_then(|p| p.shorts.iter_mut().find(|s| (s.start_seconds, s.end_seconds) == span)) {
                            short.captions = Some(lines);
                            open.dirty_at = Some(Instant::now());
                            open.caption_drafts.clear();
                        }
                    }
                }
                Err(error) => self.errors.push(format!("Captions couldn't be made: {error}")),
            },
            Reply::Captioned { task, made } => {
                let started = self.end(task);
                if made > 0 {
                    self.done.push((format!("Made captions for {made} Short{}", if made == 1 { "" } else { "s" }), started));
                }
            }
            Reply::Rendered { task, job, result } => {
                let started = self.end(task);
                match result {
                    Ok(renders) => {
                        if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                            let count = renders.shorts.len() + renders.longer_videos.len();
                            open.rendered = Some(renders);
                            open.dirty_at = Some(Instant::now());
                            self.done.push((format!("Rendered {count} clip{}", if count == 1 { "" } else { "s" }), started));
                            self.tab = Tab::Clips;
                        }
                    }
                    Err(error) => self.errors.push(format!("The clips couldn't be rendered: {error}")),
                }
            }
            Reply::Imported { task, name, result } => {
                let started = self.end(task);
                match result {
                    Ok(job) => {
                        self.done.push((format!("Imported {name}"), started));
                        self.refresh_projects();
                        self.open_when_free(&job);
                    }
                    Err(error) => self.errors.push(format!("{name} couldn't be imported: {error}")),
                }
            }
            Reply::Changed { done, result, open, work } => {
                let started = match work {
                    Work::Quick => None,
                    Work::Task(task) => Some(self.end(task)),
                    Work::Since(started) => Some(started),
                };
                match (result, started) {
                    (Ok(value), started) => {
                        match started {
                            Some(started) => self.done.push((done, started)),
                            None => self.toasts.push(done),
                        }
                        if let Some(job) = value.get("jobId").and_then(Value::as_str).filter(|_| open) {
                            self.open_when_free(job);
                        }
                    }
                    (Err(error), _) => self.errors.push(error),
                }
                self.pending.remove("projects");
                self.pending.remove("downloads");
                self.refresh_projects();
                self.refresh_downloads();
            }
            Reply::Saved { result: Ok(()), .. } => self.unsaved = false,
            Reply::Saved { job, result: Err(error) } => {
                // It's tried again in a while, and when the project closes.
                if let Some(open) = self.open.as_mut().filter(|o| o.job == job) {
                    open.dirty_at.get_or_insert_with(|| Instant::now() + Duration::from_secs(5));
                }
                if !std::mem::replace(&mut self.unsaved, true) {
                    self.errors.push(format!("Your changes to {} couldn't be saved: {error}", self.project_name(&job)));
                }
            }
        }
    }

    /// Opens a project that was just made, unless there's work going on for the one that's open.
    fn open_when_free(&mut self, job: &str) {
        if self.tasks.is_empty() {
            self.open_project(job);
        }
    }

    fn start_engine_then_wait(&mut self) {
        self.start_engine();
        if self.engine == EngineState::Starting {
            let (sender, ctx) = (self.sender.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                let _ = sender.send(Reply::Health(engine::healthy()));
                ctx.request_repaint();
            });
        }
    }

    fn refresh_codex_if_used(&mut self) {
        if self.open.as_ref().is_some_and(|o| o.settings.ai_provider == "codex") {
            self.spawn(|| Reply::Codex(engine::request("GET", "/api/boss/codex", None, Some(Duration::from_secs(20))).unwrap_or_default()));
        }
    }

    fn opened(&mut self, job: String, meta: Summary, state: Value) {
        let plan: Option<Plan> = state.get("plan").filter(|p| !p.is_null()).and_then(|p| serde_json::from_value(p.clone()).ok());
        let duration = meta.duration_seconds.unwrap_or(0.0);
        let mut open = Open {
            job: job.clone(),
            name: model::without_extension(&meta.name).to_owned(),
            size: meta.source_size,
            duration,
            messages: state.get("messages").and_then(|m| serde_json::from_value(m.clone()).ok()).unwrap_or_default(),
            plan,
            rendered: state.get("rendered").filter(|r| !r.is_null()).and_then(|r| serde_json::from_value(r.clone()).ok()),
            settings: Settings::from_saved(state.get("settings")),
            state,
            transcript: Vec::new(),
            transcription: None,
            polled_at: Instant::now() - Duration::from_secs(60),
            source: None,
            source_error: None,
            player: None,
            selected: None,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty_at: None,
            view: (0.0, duration.max(1.0)),
            layout_edit: None,
            caption_drafts: HashMap::new(),
        };
        if open.plan.as_ref().is_some_and(|p| !p.shorts.is_empty() || !p.longer_segments.is_empty()) {
            self.tab = Tab::Clips;
        } else {
            self.tab = Tab::Producer;
        }
        // The source on disk, read for the player off the UI thread.
        match self.folder.as_deref().and_then(|f| engine::source_path(f, &job)) {
            Some(path) => {
                let job = job.clone();
                self.spawn(move || Reply::Probed { result: streamcuts::ffmpeg::probe(&path), job });
            }
            None => open.source_error = Some("The project's video isn't in Video Chat's folder.".into()),
        }
        self.open = Some(open);
        self.prompt.clear();
        self.error = None;
        self.transcript_query.clear();
        self.pending.remove("transcript");
        self.poll_transcript();
    }

    /// Polls what changes on its own: the project list, downloads, and the open project's transcript. Out of sight it
    /// does only while something's going on, for when that's done.
    fn poll(&mut self) {
        if self.engine != EngineState::Running {
            return;
        }
        let shown = self.drawn_at.elapsed() < SHOWN;
        let downloading = self.downloads.iter().any(|d| d.status == "downloading");
        let waiting = self.downloads.iter().any(Download::waiting);
        let working = !self.tasks.is_empty() || !lock(&self.planning).is_empty() || self.projects.iter().any(|p| p.transcription.active());
        let (projects, downloads) = looks(shown, downloading, waiting, working);
        if projects.is_some_and(|every| self.projects_at.elapsed() > every) {
            self.refresh_projects();
        }
        if downloads.is_some_and(|every| self.downloads_at.elapsed() > every) {
            self.refresh_downloads();
        }
        if !shown {
            if let Some(next) = projects.into_iter().chain(downloads).min() {
                self.ctx.request_repaint_after(next);
            }
            return;
        }
        let transcribing = self.open.as_ref().is_some_and(|o| o.transcription.as_ref().is_none_or(Transcription::active));
        if transcribing && self.open.as_ref().is_some_and(|o| o.polled_at.elapsed() > Duration::from_secs(3)) {
            self.poll_transcript();
        }
        self.ctx.request_repaint_after(Duration::from_secs(1));
    }
}

/// Drawn this recently, the pane is on screen.
const SHOWN: Duration = Duration::from_secs(2);

/// How often to look at the projects and at the downloads, if at all.
fn looks(shown: bool, downloading: bool, waiting: bool, working: bool) -> (Option<Duration>, Option<Duration>) {
    let downloads = match (shown, downloading, waiting) {
        (true, false, false) => Some(15),
        (true, ..) => Some(2),
        (false, true, _) => Some(5),
        // It can be hours before they start.
        (false, false, true) => Some(30),
        (false, false, false) => None,
    };
    ((shown || working).then_some(Duration::from_secs(5)), downloads.map(Duration::from_secs))
}

/// What a download and a project's transcript are called in the list of jobs.
fn download_job(download: &Download) -> String {
    format!("download:{}", download.key)
}

fn transcript_job(project: &Summary) -> String {
    format!("transcript:{}", project.job_id)
}

/// Waits (on a background thread) until the project has a transcript to work from: some of it for chat, all of it
/// for a clip plan (`whole`). Starts transcription when it isn't going. Returns the segments and how far they reach.
fn wait_for_transcript(
    job: &str,
    settings: &Settings,
    going: bool,
    whole: bool,
    step: impl Fn(&str),
) -> Result<(Vec<Segment>, f64), String> {
    let path = format!("/api/boss/jobs/{}/transcription", engine::encode(job));
    let status = |since: usize| -> Result<Transcription, String> {
        engine::request("GET", &format!("{path}?since={since}"), None, Some(Duration::from_secs(30))).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    };
    let mut current = status(usize::MAX >> 12)?;
    if !going && matches!(current.state.as_str(), "idle" | "error" | "") {
        let body = json!({"jobId": job, "device": settings.transcription_device, "model": settings.transcription_model});
        engine::request("POST", "/api/boss/transcribe", Some(&body), Some(Duration::from_secs(120)))?;
        current = status(usize::MAX >> 12)?;
    }
    loop {
        let ready = if whole { current.state == "done" } else { current.chunks_done > 0 };
        if ready {
            break;
        }
        if !current.active() {
            return Err(current.error.clone().unwrap_or_else(|| "Transcription stopped before it was done. Resume it, then try again.".into()));
        }
        let text = match (current.state.as_str(), whole) {
            ("queued", _) => "Waiting for another project's transcription to finish first".to_owned(),
            (_, true) => format!("Transcribing {}%; the clip plan starts when it's done", current.percent()),
            (_, false) => "Transcribing the first part; chat starts as soon as it's ready".to_owned(),
        };
        step(&text);
        std::thread::sleep(Duration::from_secs(3));
        current = status(usize::MAX >> 12)?;
    }
    let all = status(0)?;
    Ok((all.segments, all.covered_seconds))
}

impl CanopyApp for VideoChat {
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut dyn Host) {
        self.drawn_at = Instant::now();
        view::draw(self, ui, host);
    }

    fn tick(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        self.take_replies();
        self.poll();
        self.save_soon();
        if self.open.as_ref().is_some_and(|open| open.dirty_at.is_some()) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        for copied in self.copies.finished() {
            for name in &copied.names {
                host.exported(copied.dir.join(name));
            }
            if copied.names.is_empty() {
                self.toasts.extend(copied.said);
            }
            self.errors.extend(copied.problem);
        }
        for toast in self.toasts.drain(..) {
            host.toast(toast);
        }
        for (text, started) in self.done.drain(..) {
            host.done(text, started);
        }
        for error in self.errors.drain(..) {
            host.error(error);
        }
    }

    /// Downloads and transcripts are the engine's, which finishes them after Canopy closes. The rest is for this pane,
    /// which has to be there for what comes back.
    fn jobs(&self) -> Vec<Job> {
        let mut jobs = Vec::new();
        for download in self.downloads.iter().filter(|d| d.status == "downloading") {
            let id = download_job(download);
            let (started, from) = self.first_seen(&id);
            jobs.push(Job {
                detail: download.speed.clone().unwrap_or_default(),
                progress: Some((download.percent / 100.0) as f32),
                from,
                outlives: true,
                ..Job::new(id, format!("Downloading {}", download.name()), started)
            });
        }
        for project in self.projects.iter().filter(|p| p.transcription.active()) {
            let id = transcript_job(project);
            let (started, from) = self.first_seen(&id);
            let running = project.transcription.state == "running";
            jobs.push(Job {
                progress: project.transcription.fraction().filter(|_| running),
                started: running.then_some(started),
                from,
                stops: false,
                outlives: true,
                ..Job::new(id, format!("Transcribing {}", model::without_extension(&project.name)), started)
            });
        }
        for task in self.tasks.iter().filter(|task| task.lasting) {
            let (detail, progress) = lock(&task.step).clone();
            let title = if task.project.is_empty() { task.what.clone() } else { format!("{} · {}", task.what, task.project) };
            jobs.push(Job { detail, progress, stops: false, ..Job::new(format!("task:{}", task.id), title, task.started) });
        }
        let mut plans: Vec<(String, Planning)> = lock(&self.planning).iter().map(|(job, plan)| (job.clone(), plan.clone())).collect();
        plans.sort_by_key(|(_, plan)| plan.started);
        for (job, plan) in plans {
            let title = format!("Planning clips for {}", self.project_name(&job));
            jobs.push(Job { detail: plan.step, stops: false, ..Job::new(format!("plan:{job}"), title, plan.started) });
        }
        jobs.extend(self.copies.jobs());
        jobs
    }

    fn stop_job(&mut self, id: &str) {
        if let Some(key) = id.strip_prefix("download:") {
            self.change("POST", format!("/api/twitch/downloads/{}/pause", engine::encode(key)), None, "Download paused. Resume it in Video Chat");
        } else if let Some(number) = id.strip_prefix("task:") {
            // The engine can't stop these, but closing needn't wait for them.
            self.tasks.retain(|task| task.id.to_string() != number);
        } else if let Some(job) = id.strip_prefix("plan:") {
            lock(&self.planning).remove(job);
        } else {
            self.copies.stop(id);
        }
    }

    fn receive(&mut self, files: Vec<SharedFile>, _host: &mut dyn Host) -> Receipt {
        let mut receipt = Receipt::default();
        for file in files {
            if accepts(&file) {
                self.import(file.path);
                receipt.accepted += 1;
            } else {
                receipt.skipped.push(file.name);
            }
        }
        if receipt.accepted > 0 {
            receipt.note = Some(if receipt.accepted == 1 { "Importing the video into Video Chat".into() } else { format!("Importing {} videos into Video Chat", receipt.accepted) });
        }
        receipt
    }

    fn open_document(&mut self, id: &str, _host: &mut dyn Host) {
        self.open_project(id);
    }

    fn save(&mut self) -> Result<(), String> {
        self.save_now()
    }

    fn title(&self) -> String {
        self.open.as_ref().map(|o| o.name.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Said;

    /// Video Chat without its engine, which tests never look for, start or talk to.
    fn app() -> VideoChat {
        let dir = std::env::temp_dir();
        VideoChat::unstarted(Place { space: None, projects_dir: dir.clone(), data_dir: dir.clone(), exports_dir: dir }, &egui::Context::default())
    }

    fn tick(app: &mut VideoChat) -> Said {
        let mut said = Said::default();
        app.tick(&egui::Context::default(), &mut said);
        said
    }

    fn download(key: &str, status: &str, percent: f64) -> Download {
        Download { key: key.into(), status: status.into(), percent, file_name: Some(format!("{key}__Night {key}.mp4")), ..Default::default() }
    }

    fn project(job: &str, state: &str, chunks_done: u32) -> Summary {
        let transcription = model::Progress { state: state.into(), chunks_done, chunk_count: 10 };
        Summary { job_id: job.into(), name: format!("{job}.mp4"), transcription, ..Default::default() }
    }

    #[test]
    fn downloads_are_jobs_that_say_when_they_are_done_or_stop() {
        let mut app = app();
        let failed = Download { error: Some("No login".into()), ..download("b", "error", 3.0) };
        // What was over already when Canopy opened isn't news.
        app.apply(Reply::Downloads(Ok(vec![download("a", "downloading", 40.0), download("b", "scheduled", 0.0), download("c", "done", 100.0), download("d", "error", 9.0)])));
        let jobs = app.jobs();
        assert_eq!(jobs.len(), 1, "a scheduled one can be hours away");
        assert_eq!((jobs[0].id.as_str(), jobs[0].title.as_str()), ("download:a", "Downloading Night a"));
        assert!(jobs[0].stops && jobs[0].outlives);
        assert_eq!((jobs[0].progress, jobs[0].from), (Some(0.4), 0.4));
        // How far along it was when first seen stays.
        app.apply(Reply::Downloads(Ok(vec![download("a", "downloading", 60.0), download("b", "scheduled", 0.0)])));
        assert_eq!((app.jobs()[0].progress, app.jobs()[0].from, app.jobs()[0].started), (Some(0.6), 0.4, jobs[0].started));
        let said = tick(&mut app);
        assert!(said.done.is_empty() && said.errors.is_empty());

        app.apply(Reply::Downloads(Ok(vec![download("a", "done", 100.0), failed.clone()])));
        assert!(app.jobs().is_empty() && app.seen.is_empty());
        let said = tick(&mut app);
        assert_eq!((said.done, said.errors), (vec!["Downloaded Night a".to_owned()], vec!["Downloading Night b stopped: No login".to_owned()]));
        app.apply(Reply::Downloads(Ok(vec![download("a", "done", 100.0), failed])));
        let said = tick(&mut app);
        assert!(said.done.is_empty() && said.errors.is_empty(), "said once");
    }

    #[test]
    fn transcripts_are_jobs_the_engine_finishes_by_itself() {
        let mut app = app();
        app.apply(Reply::Projects(Ok(vec![project("one", "running", 2), project("two", "queued", 0), project("three", "done", 10)])));
        let jobs = app.jobs();
        assert_eq!(jobs.iter().map(|job| job.title.as_str()).collect::<Vec<_>>(), ["Transcribing one", "Transcribing two"]);
        assert!(jobs.iter().all(|job| !job.stops && job.outlives));
        assert_eq!((jobs[0].progress, jobs[0].from, jobs[1].progress, jobs[1].started), (Some(0.2), 0.2, None, None));
        app.apply(Reply::Projects(Ok(vec![project("one", "done", 10), project("two", "error", 0), project("three", "done", 10)])));
        assert!(app.jobs().is_empty());
        let said = tick(&mut app);
        assert_eq!(said.done, ["Transcribed one"]);
        assert!(said.errors.len() == 1 && said.errors[0].starts_with("Transcribing two stopped"));
    }

    #[test]
    fn each_task_is_on_its_own_and_closing_can_give_up_on_it() {
        let mut app = app();
        let (opening, _) = app.begin("Opening the project", false);
        assert!(app.jobs().is_empty(), "over in a moment");
        assert_eq!(app.busy().as_deref(), Some("Opening the project"));
        let (render, _) = app.begin("Rendering 5 clips", true);
        let (captions, step) = app.begin("Making captions for 4 Shorts", true);
        app.end(opening);
        // One that fails ends only itself.
        app.apply(Reply::Rendered { task: render, job: "one".into(), result: Err("No room".into()) });
        assert_eq!(tick(&mut app).errors, ["The clips couldn't be rendered: No room"]);
        *lock(&step) = ("Captions for Short 2 of 4".into(), Some(0.25));
        assert_eq!(app.busy().as_deref(), Some("Captions for Short 2 of 4"));
        let jobs = app.jobs();
        assert_eq!((jobs.len(), jobs[0].title.as_str(), jobs[0].progress), (1, "Making captions for 4 Shorts", Some(0.25)));
        assert!(!jobs[0].stops && !jobs[0].outlives, "the engine can't stop it, and it's lost if Canopy closes");
        app.apply(Reply::Captioned { task: captions, made: 4 });
        assert_eq!(tick(&mut app).done, ["Made captions for 4 Shorts"]);
        assert!(app.jobs().is_empty() && app.busy().is_none());

        // A project that can't be made from a download doesn't leave the pane busy. (`done` without refreshing the lists.)
        let (task, _) = app.begin("Making a project from the download", true);
        app.pending.extend(["projects", "downloads"]);
        assert!(app.jobs().len() == 1 && task > captions);
        app.stop_job(&app.jobs()[0].id);
        assert!(app.jobs().is_empty() && app.busy().is_none());
        assert!(app.end(task).elapsed() < Duration::from_secs(1), "already given up on");
    }

    #[test]
    fn a_clip_plan_is_a_job_and_says_how_it_went() {
        let mut app = app();
        app.projects = vec![project("one", "done", 10), project("two", "done", 10)];
        let started = Instant::now();
        for (n, job) in ["two", "one"].into_iter().enumerate() {
            lock(&app.planning).insert(job.into(), Planning { step: "Building the clip plan".into(), started: started + Duration::from_millis(n as u64) });
        }
        let jobs = app.jobs();
        assert_eq!(jobs.iter().map(|job| job.title.as_str()).collect::<Vec<_>>(), ["Planning clips for two", "Planning clips for one"], "oldest first");
        assert_eq!((jobs[0].detail.as_str(), jobs[0].stops, jobs[0].outlives), ("Building the clip plan", false, false));
        app.stop_job("plan:two");
        assert_eq!(app.jobs().len(), 1);
        app.apply(Reply::Planned { job: "one".into(), started, settings: Settings::from_saved(None), result: Err("Out of quota".into()) });
        assert_eq!(tick(&mut app).errors, ["The clip plan for one couldn't be made: Out of quota"]);
    }

    #[test]
    fn out_of_sight_it_only_looks_while_something_is_going_on() {
        let seconds = |(projects, downloads): (Option<Duration>, Option<Duration>)| (projects.map(|d| d.as_secs()), downloads.map(|d| d.as_secs()));
        assert_eq!(seconds(looks(true, false, false, false)), (Some(5), Some(15)));
        assert_eq!(seconds(looks(true, false, true, false)), (Some(5), Some(2)));
        assert_eq!(seconds(looks(false, false, false, false)), (None, None));
        assert_eq!(seconds(looks(false, true, true, false)), (None, Some(5)));
        assert_eq!(seconds(looks(false, false, true, false)), (None, Some(30)), "a scheduled download can start");
        assert_eq!(seconds(looks(false, false, false, true)), (Some(5), None));
    }
}
