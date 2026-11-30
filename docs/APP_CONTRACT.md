# How an app joins Canopy

Canopy shows apps side by side in one window, inside a **space**. A space is a folder you can see on disk; every app keeps its work for that space inside it, and all apps share the space's `Files` folder. Each app still runs on its own from its own exe. This page is the contract an app follows to do both.

## The space folder

```
<space>/
  canopy-space.json   {"version":1,"id":"…","name":"Launch week","color":"clay","createdAt":…}
  Files/              shared files: imports come from here, exports land here
  Folio/              Folio's carousels for this space (*.folio.json)
  .canopy/forma/      Forma's projects, media library and recovery copy for this space
  .canopy/folio/      Folio's recovery copy for this space
  Moodboard/           Moodie's native boards (*.moodboard.json) and copied images/videos in assets/
  .canopy/canopy/     which apps were open, so the space reopens the way you left it
```

Spaces are listed in `%APPDATA%\Canopy\spaces.json`. Taking a space off the list leaves its folder alone, and **Open a space folder** brings it back (on this computer or another one).

## Electron apps: `app-host.cjs`

Forma and Folio are Electron apps. Everything their main process does for the editor lives in `app-host.cjs` at the app's root. The standalone `main.cjs` and Canopy both call it, so there is one copy of the logic:

```js
module.exports = {
  id: 'forma', name: 'Forma', accent: 'clay',
  schemes: [/* custom schemes, registered by whoever hosts the app before it is ready */],
  check: () => null,              // optional: a message when this checkout can't run (Forma: bundle missing)
  documents: async ({dataDir, canopy}) => [{id, name, savedAt, detail}],  // optional: projects, for Canopy's sidebar
  create(context) { return host; }
};
```

`create(context)` receives:

| Field | Standalone | Inside Canopy |
| --- | --- | --- |
| `ipc` | `ipcMain` | a router scope: same API, but calls are routed to the page that made them, so two apps can both register `load-recovery` |
| `dataDir` | the app's `userData` | `<space>/.canopy/<id>` |
| `session` | `session.defaultSession` | the app's own session for this space (`persist:canopy-<space>-<id>`) |
| `webContents()`, `window()` | the app's window | the app's view, Canopy's window |
| `documentsDir`, `exportDirectory`, `discoveryFile` | as before | Documents, `<space>/Files`, Forma's usual MCP discovery file |
| `canopy` | `null` | `{space: {id, name, dir}, projectsDir: <space>/Folio, filesDir: <space>/Files, saveFile({name, data})}` |

and returns:

| Field | Purpose |
| --- | --- |
| `preload`, `entry`, `additionalArguments` | how to load the editor. Inside Canopy, `additionalArguments` carries `--canopy={"space":"…"}`, which the preload exposes as `desktop.canopy` / `formaDesktop.canopy` |
| `checkpoint()` | saves the open work; Canopy calls it before switching spaces or closing |
| `receive(files)` | takes `[{path, name, type, size}]` from the space and returns `{accepted, skipped}` |
| `listDocuments()`, `openDocument(id)` | the sidebar's Projects list, and opening one of them |
| `dispose()` | removes IPC handlers and protocol handlers, stops servers |

Inside Canopy an app should not show its own save dialogs for exports: hand the bytes to `canopy.saveFile`, or let a download happen. Canopy saves every download from an app's session into `Files`.

## Web apps (StreamCuts)

StreamCuts runs as its local web app. Canopy starts it like `StreamCutsLauncher` does (backend on :4000, editor on :3000), or uses copies already running, and stops only what it started. Its page gets `preloads/web-app.cjs`, which:

- sets `window.canopy = {hosted: true, app, space, saveFile(name, blob)}`;
- delivers files sent from the space as a **paste**: each file is fetched from `canopy-file://files/<name>` and dispatched as a `paste` event, which StreamCuts imports and places at the playhead. If nothing takes the paste (no project open), Canopy says so.

Downloads from StreamCuts (clip exports) land in `Files`. Full video exports use StreamCuts' own save picker, which streams long videos to disk; save them into the space's `Files` folder to share them.

## Native apps: drop positions

Native apps implement `canopy_ui::CanopyApp`. Menu sends and command-line opens call `receive`; a drag onto a pane or standalone window calls `receive_at` with the drop position in egui window coordinates. Its default implementation delegates to `receive`, so apps that do not place files at the pointer need no special handling. A native app can compare the position with its last drawn content rectangle and convert it to document coordinates. Explorer drops are routed to the pane under the pointer; files dropped onto the sidebar go to the space's Files folder. On Windows, `os_drop_position` reads the screen cursor when the drop is delivered because winit's OLE drag handler does not forward drag coordinates; this position is therefore approximate if the pointer moves before the next frame.

## Shared settings

Keys for stock services and the person's own media folders are set once, in Canopy's Settings (the gear at the top right), for every space and app: `canopy_core::settings::Settings::load()` reads `<profile>\settings.json` (`CANOPY_PROFILE`, else `%APPDATA%\Canopy`), whether the app runs inside Canopy or alone. Fields: `giphyKey`, `pixabayKey`, `freesoundKey`, `sounds`, `pictures`, `videos`. An app that runs alone can show the same form with `canopy_ui::shared_settings_ui` and `save()`. StreamCuts' Codex looks in the folders before it uses a key.

## Crash logs

When native Canopy, or an app running alone, crashes, what happened is written first to a text file in the profile folder: `<profile>\crashes\Canopy 2026-11-30 10-21-31.txt` (`%APPDATA%\Canopy\crashes`, or under `CANOPY_PROFILE`). It has the message and where it happened, the app whose code was running, the thread (a crash on the main one closes the program), the exe and its date, and what was running. The newest 20 are kept, and they stay on the computer. `run_standalone` and Canopy's `main` turn this on (`canopy_ui::log_crashes`), and Canopy draws (and ticks) each app inside `canopy_ui::drawing`, so an app has nothing to do. Release builds keep functions' names for these logs (`strip = "debuginfo"`).

## Native apps: long work

`CanopyApp::ui` only runs while an app is on screen. Anything that takes a while (exports, transcripts, big copies, waiting for another program) goes on a thread, and three methods, which do nothing by default, keep it going and visible:

| Method | Purpose |
| --- | --- |
| `tick(ctx, host)` | Called for every open app, on screen or not, whenever Canopy wakes up, before any `ui`, and also while the window is minimized. Take in what's finished, start what's next and autosave here, **not in `ui`**. Draw nothing. Threads wake Canopy with `ctx.request_repaint()` when they're done; while there are jobs it also looks every second. |
| `jobs()` | The long work going on, as `canopy_ui::Job`: an `id` that stays the same, a title ("Exporting Trip"), a `detail` ("Listening, on the graphics card"), `progress` from 0 to 1 (`None` when there's no telling), and `started` (`None` while it waits its turn). For work that was already going when it was first seen, `from` is how far along it was, so the time left is right. It's called often, so keep it quick. |
| `stop_job(id)` | Stops one of them. It leaves `jobs()` once it has cleaned up after itself, leaving nothing half done. Set `stops: false` for work that can't be stopped: there's no Stop button then, but when Canopy closes `stop_job` is still called and should just drop it. |

Canopy lists all the jobs behind a button in the top bar (and on Where to?); an app running alone has it at the bottom right. Jobs shorter than 0.6 s don't show. Closing the window asks first: keep it open, close when it's done (minimized until then), or stop everything and close. If something fails meanwhile, the window doesn't close by itself. Work that carries on after Canopy closes (Video Chat's engine downloads and transcribes by itself) sets `outlives: true`, and doesn't hold closing up.

- **Leaving a space, or closing an app's pane,** saves the app but keeps it running out of sight while it has jobs, and coming back shows the same one. It closes by itself once its work is done. When all its jobs outlive it, one open copy of the app is enough, so a second one isn't kept for them, and such a job is listed once.
- **Keep results with what they're for.** Another project can be open, or a clip moved, by the time work is done. Remember which project (and clip) it was for, and put the result there. StreamCuts does this for captions, and keeps an edit by Codex until its project is opened.
- **Saying how it went:** `host.exported(path)` for a new file in `exports_dir`, `host.done(text, started)` for other finished work, and `host.error(text)` for what went wrong. An error stays on a card until it's dismissed; a `toast` is gone after 5 s, so it's only for things that don't matter if they're missed. When the window isn't in front, exports and errors also show as Windows notifications, and so does `done` for work that took 5 s or more (`canopy_ui::LONG_WORK`; a file dropped from Explorer leaves Explorer in front, so quick work would always have one). Say a repeating problem, such as a failing autosave, once until it works again, and keep trying.
- **Saving:** edits only count as saved once they are. Don't open another project when the open one can't be saved.

Notifications show as "Canopy", or the app's own name when it runs alone, with the icon kept in `<profile>\icons`. Set `CANOPY_NO_NOTIFICATIONS=1` in tests and scratch runs so none appear. Use `canopy::copying::Copies` (in the Canopy crate) or `canopy_core::files::copy_watched` (anywhere) to copy big files, and `canopy_ui::reveal` to show things in Explorer.

## Native apps: editing a picture in Folio and getting it back

`Host::open_in(app, document)` shows another app and calls its `open_document(document)`. Besides project ids, Folio and StreamCuts use it for a round trip:

1. The sender calls `open_in("folio", "edit-picture:" + {"path": <picture>, "app": <its own id>, "reply": <any string>})` (JSON). StreamCuts does this from a picture clip's right-click menu, with `reply` = `{"project": <id>, "media": <id>}`.
2. Folio opens the picture at its own size (format `custom`, `customSize`), as an element on a transparent slide, or reopens the project it made from that picture (or from its edited copy) before. The link is kept in the project as `pictureEdit`.
3. Save (button or Ctrl+S) writes the first slide as a PNG, `<name> (edited).png` in the exports folder (`Files`), the same file on every save, and calls `open_in(<app>, "edited-picture:" + {"path": <that PNG>, "reply": <reply as given>})`.
4. StreamCuts points the picture's media at the edited file (one undo step; the clips keep their place), opening the project it came from if another one is open. The original file is never changed.

Running alone, `open_in` returns false: StreamCuts says the feature needs Canopy, and Folio still writes the PNG.

## Moving files between apps

- **Drag** a file from the sidebar onto any app. It arrives as a normal file drop, so every app's own drop handling works.
- **Double-click** a file to send it to the app on screen (or the first app that can open it), or **right-click** for *Send to Forma / Folio / StreamCuts*.
- **Exports** from any app land in `Files`, and show up in the sidebar for the next app.

What each app takes:

| App | Takes |
| --- | --- |
| Forma | PNG, JPEG, WebP, SVG, MP4, WebM and Ogg video (as layers), `.forma` and Forma `.json` projects |
| Folio | PNG, JPEG and WebP under 15 MB (as movable image layers), `.folio.json` projects |
| StreamCuts | pictures (SVGs too), video and audio (added at the playhead of the open project) |
| Moodie | PNG, JPEG and WebP images, plus MP4, MOV, WebM, MKV, M4V and AVI videos (placed on its infinite canvas with the drop point) |
