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

When native Canopy, or an app running alone, crashes, what happened is written first to a text file in the profile folder: `<profile>\crashes\Canopy 2026-11-30 10-21-31.txt` (`%APPDATA%\Canopy\crashes`, or under `CANOPY_PROFILE`). It has the message and where it happened, the app that was drawing, the thread (a crash on the main one closes the program), the exe and its date, and what was running. The newest 20 are kept, and they stay on the computer. `run_standalone` and Canopy's `main` turn this on (`canopy_ui::log_crashes`), and Canopy draws each app inside `canopy_ui::drawing`, so an app has nothing to do. Release builds keep functions' names for these logs (`strip = "debuginfo"`).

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
