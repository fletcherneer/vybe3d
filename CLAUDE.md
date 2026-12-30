# vybe3d

A modern, cross-platform (Ubuntu first, then macOS and Windows) Rust rebuild of **Bryce 3D** (MetaCreations, 1997–98). The goal is full feature parity with the original, plus modern controls. vybe3d must load every asset shipped on the original CD.

## Asset and legal policy (non-negotiable)
- The CD (`Bryce3DCD.iso`) and everything taken from it are copyrighted. **Never commit them**, and never commit anything derived from them either: extracted files, converted textures, decompiled code, Ghidra projects or screenshots. `.gitignore` covers `*.iso`, `re/extracted/`, `re/ghidra/projects/`, `re/ghidra/out/`, `re/bench/`, `re/wine/` and `assets-cache/`.
- Users get the assets through `vybe3d import [disc|image|device]`, which copies them from their own CD into a private local library.
- Small data tables that the original needs at runtime (e.g. the noise seed) are read from the user's own binaries at import time (`vybe_formats::pe`). Never hardcode them.
- Reverse engineering is only for interoperability, meaning file formats and algorithm behaviour. Write clean-room Rust from the documented understanding (`docs/formats/*.md`). Never paste decompiled code into `crates/`.
- The UI is our own design. Don't copy Bryce's artwork or pixel layout.
- Never link to, name sources for, or tell users how to download Bryce or its disc images (e.g. archive.org copies), in code, docs, issues or replies. Users bring their own copy.
- Keep "Bryce" out of the project's name, logo and branding; use it only to say which files vybe3d opens.

## Legal check before shipping (REQUIRED, every time)
The maintainer cares a great deal about this. **Before every commit, push, PR or release, run this check and report the result** (say what was checked and anything found). Don't skip it for "small" changes, and don't commit or push if something fails: fix it or ask.
1. **No CD content staged or in history.** Look at what's going in: `git status --short`, `git diff --cached --stat`. Nothing from `re/extracted/`, no `*.iso`/`*.cdr`, no `.bsk/.mat/.obp/.br3/.brt/.tme/.dat`, no PDFs, no images or renders (screenshots and thumbnails can show Bryce content), no `*.vybe` (they carry sky settings and previews). No binaries: `git diff --cached --numstat | grep '^-'` must be empty.
2. **No decompiled code or Bryce data in the diff.** Scan the added lines: `git diff --cached | grep -nE 'undefined[0-9]|FUN_[0-9a-f]{8} *\(|DAT_[0-9a-f]{6}|LAB_'`. A hit on a function name cited in prose as evidence (like the RE recipe below) is fine; a hit on a block of decompiled code is not. Also look for big hex/number tables, which must not be copied from Bryce binaries (read them at runtime via `vybe_formats::pe` instead). Format docs describe layouts in our own words. Short addresses and offsets as evidence are fine; Bryce's text (user guide, help, ReadMe) isn't: paraphrase, don't quote.
3. **Third-party code keeps its license.** Anything ported or copied from another project (like `crates/vybe-is3/src/blast.rs`, zlib license) keeps the original notice, is marked as altered, is reflected in that crate's `license` field, and is credited in the README's License section. Every new dependency must be permissively licensed (MIT/Apache/BSD/Zlib/ISC/Unicode/OFL-style). Check with `cargo metadata --format-version 1` and flag any GPL/AGPL/LGPL/MPL/SSPL/BUSL/unknown license that has no permissive alternative.
4. **The user-facing docs are still true.** README.md (status, import instructions, the Legal section's claims: "no Bryce content", "code is original apart from credited parts", ".vybe files link to library assets") and CONTRIBUTING.md must match what the code now does. Update them in the same change.
5. **The import path stays clean.** `vybe-import` copies only from a source the user names or the disc in their drive, verifies it's the Bryce CD, skips third-party installers, writes only to the user's private library, and never downloads anything.
6. **No secrets or personal details.** Run `git diff --cached | grep -niE 'api[_-]?key|secret|token|password|BEGIN .*KEY'`. Don't add the maintainer's email or other personal details to files (license copyright reads "The vybe3d contributors").
7. **Releases (binaries) also need:** a bundled third-party license notice file (crates plus egui's fonts: OFL-1.1 and the Ubuntu Font License; e.g. generated with `cargo-about`), and no Bryce content in the package.

## Layout
```
crates/
  vybe-iso     ISO 9660/Joliet reader
  vybe-is3     InstallShield 3 archive + PKWARE DCL explode (unpacks data.1)
  vybe-ccmf    CCmF "Resource Composite File" container reader (docs/formats/ccmf.md)
  vybe-tools   RE/extraction CLI: `vybe-tools ls|extract <iso> <out>`, `vybe-tools ccmf <file> [--dump dir]`
  vybe-formats payload decoders on top of vybe-ccmf: sky (C3dBaseSky/C3dSunLight/.bsk, docs/formats/sky.md);
               material (C3dBaseMaterial/.mat: colour + value channels with texture slots, docs/formats/material.md);
               texture (C3dTexture/.brt: up to 3 noise components + combination, docs/formats/texture.md);
               pe (reads exports from the user's Bryce DLLs, and the texture noise tables Bryce 3D.exe
               writes at start-up: `bryce_texture_tables`); preview (`rle2` preset thumbnails:
               Bryce's own renders, our ground truth, docs/formats/preview.md); tiff (baseline reader:
               palette/grey/RGB(A), the tiff crate can't do palette); dxf (3DFACE meshes); scene (.br3:
               object tree, placement matrices, cameras + which one renders, torus radii, embedded
               materials/textures/sky, and the `.obp` model libraries, docs/formats/scene.md); picture (CPictTexture + C3dCImage images with
               alpha, docs/formats/texture.md). Scenes' terrain grids, imported
               meshes and light settings are decoded too
  vybe-noise   Bryce-compatible noise tables + lattice hashes (docs/formats/noise.md)
  vybe-import  builds the user's private asset library from THEIR OWN CD: image file, raw device or mounted
               folder; verifies it's the Bryce CD (data.1 holds "Bryce 3D.exe"), skips third-party installers,
               refuses non-empty non-library destinations. Used by `vybe3d import` and `vybe-tools extract`
  vybe-core    the document model, no UI/GPU code (so the editor, CLI and future CPU renderer share it):
               mesh (Mesh, Primitive, CPU `thumbnail` rasterizer), material (ObjectMaterial = Bryce Material +
               preset ref + preview colour; `shading()` feeds the viewport, `texture_use()` says which
               channels take the texture),
               scene (Scene = objects + SceneSky +
               selection; objects are addressed by ObjectId, never list index; snapshot History over objects
               and sky; `edit_settled`), camera (orbit Camera, `ray` takes NDC), plane (infinite
               ground/water/cloud planes: `Source::Plane`, height only, left out of bounds and
               picking; the ray tracer hits them exactly, the viewport draws a big square with a
               repeating texture tile), terrain (editable height grids: brushes,
               effects, erosion, clipping, and `from_mesh`, which makes any terrain mesh editable), names (placeholder preset names like "Untitled Preset" aren't shown: `preset_label` falls
               back to library + number; `tidy_file_name` for CD models/terrains), project (`.vybe` read/write,
               docs/formats/vybe.md; library assets are referenced, never embedded,
               except that an edited terrain is stored as its heights), import (OBJ/DXF/TIFF →
               Mesh, CD asset scan), assets (AssetCache: shared mesh cache, `safe_join`, library-relative
               Sources), br3 (Bryce scene → Scene + Camera: z flips (Bryce is left-handed), ×10 units,
               shear → Object.skew, diagonal FOV → vertical, `default_ground` off; terrains, meshes,
               slabs as planes, point/spot lights (with their gels) and grouped square lights come across, negative and intersecting objects cut their
               group's positive ones via csg (a cut face with a different material is its own object,
               linked as `file#id/cutter`); hidden objects and switched-off lights stay hidden, linked
               cameras are placed from their parent or path; the rest is skipped and listed; `read_model` gives one model
               of an `.obp` library), csg (BSP-tree mesh booleans). Errors: thiserror `Error` + a `Context` trait; `e.chain()` gives the full message
  vybe-materials procedural texture evaluator (noise kernels/octaves, filters, colour maps, combination;
               docs/formats/texture.md). `Tables` come from the user's exe (`fallback()` without it).
               vybe-bench measures it against Bryce's own previews
  vybe-render  CPU ray tracer (rayon; `adaptive` samples as Bryce does, for the bench) with Bryce's shading model (docs/formats/shading.md): bvh (triangles and exact spheres), surface
               (material + flags + textured channels → Surface), shade (trace: lighting, shadows through
               transparent layers, reflection, refraction), volume (cloud/fire materials, marched through
               their object), scene (RenderScene from a vybe-core Scene),
               sky (Background with haze, fog, sun and the cloud layers; shared `palette` with the
               viewport, which draws its own simpler clouds), mapping (texture spaces per Bryce
               mapping mode, `MappingSpace`; `PictureFrame` = how pictures wrap, mirrored by
               scene.wgsl's `picture_uv`: change both together), preview (Bryce's material preview scene, measured), moon (the moon once the sun is down, and the
               rings around sun and moon; its picture comes from the user's `prog/Data/moonimage.dat`).
               Its accuracy is measured by vybe-bench
  vybe-bench   the test bench (`make bench`, docs/testing.md): cargo test + renders of every scene,
               material and texture we have Bryce's picture of, on a live page that becomes the report
               (page.html, a local file polling run.js: no server); metric (the score: change it only
               with docs/testing.md and `VERSION`), library (reference renders in re/bench/references),
               baseline (accepted scores), cases, code (follows cargo test), run
  (planned) vybe-sky, vybe-anim
  vybe-app     the editor (eframe 0.38 + wgpu 30), binary `vybe3d [files…]`. Scene builder: primitives, CD
               models and terrain maps, material presets, picking/drag-move, undo, sky editor.
               app.rs: `App` = doc (Scene + History + Camera) · file (document::FileState) · library (skies,
               materials, assets, AssetCache, thumbnails) · ui_state; library.rs loads preset libraries
               generically (`PresetLibrary<P: Preset>`, found by library + name so projects relink); plus adding objects and the per-frame loop (undo
               settles only when no button is held and no text field has focus).
               ui/ holds the panels, one file each: material (the Material Lab window: all channels + a ray traced
               preview in a Task; channel/texture logic is `vybe_core::material::Channel`), texture (the texture editor: edits go in
               `ObjectMaterial::edited`, never into the library), terrain (the Terrain Editor window), library (shapes/models/terrains/materials/skies grids,
               hover previews; material libraries are merged under our own headings, `MATERIAL_SECTIONS`), layers (visibility/lock/reorder/delete; the sky is a pinned bottom layer),
               properties (contextual), menu, theme_picker (the theme cards in Preferences); ui/theme.rs is the whole look (light and dark: colours that differ come from
               `theme::colors(ui.visuals())`, never a single constant; appearance.rs picks the theme;
               colours by role, type sizes,
               spacing, panel and dialog sizes); ui/mod.rs has icons and shared widgets.
               viewport.rs: mouse interaction and building the renderer::Frame. renderer.rs renders offscreen
               in egui-wgpu's `prepare` (shadow map → sky/ground → meshes, 4× MSAA, reverse-Z) and blits in
               `paint`; textures.rs bakes each textured object's material into a 64³ volume over its
               bounds (background Task, cached by mesh + texture, + the object's placement for World Space mappings; the
               points are placed per Bryce mapping mode by `vybe_render::mapping::texture_point`) that the mesh shader samples in
               object space; scene.wgsl is a preview look, not Bryce's renderer. thumbs.rs renders Library
               thumbnails in the background. task.rs: `Task<T>`, the one way to run background work (thread +
               channel + repaint; dropping it tells the worker to stop): use it for any new async job.
               progress.rs is the bar in the status strip: it shows only for work longer than SHOW_AFTER
               (never for plain clicks); slow actions go through `App::start_job`, which runs them in a
               Task with input locked. Export has its own modal (live preview filling in as the progress, percentage, Cancel) and nothing in the status strip.
               document.rs is the File workflow (New/Open/Open Recent/Save/Save As/Revert, save-changes
               prompt, native dialogs via rfd, thumbnail from a viewport screenshot); export.rs is File →
               Export Image (PNG via `renderer::render_image`: off-screen render at any size + readback;
               `--export FILE --size WxH [--render]` renders and quits, handy for testing); render.rs is
               Render (Ctrl+R): vybe-render in a Task, which also prepares the scene (`App::render_scene` returns the job: building it takes seconds, so never call it on the UI thread; export does the same), then renders tile by tile (`render_tiles`, one tile per thread), shown over the viewport until the
               scene or camera changes; settings.rs is the user's preferences
               (`settings.json` in the config folder, edited in ui/preferences.rs, applied by
               `App::apply_settings`); recovery.rs autosaves unsaved work and offers it after a crash;
               gpu.rs lists graphics cards and picks the viewport's; disc.rs is File → Import
               Bryce 3D CD (vybe-import in a Task with progress, then `App::use_library` reloads in place);
               File → Open Example lists the library's own scenes (`import::example_scenes`). The winit
               dependency is only there for its `wayland-csd-adwaita` title bar (GNOME draws none)
docs/formats/  one markdown spec per reverse-engineered format
re/ghidra/     headless analysis scripts (analyze.sh, ExportDecompiled.java)
re/texture-oracle/ runs the texture evaluator of the user's own `Bryce 3D.exe` (32-bit harness):
               ground truth for vybe-materials
re/bryce-wine/ runs the user's own installed Bryce under Wine in a nested X server (Xephyr) and drives
               Render to Disk with xdotool: reference renders for tests (render.sh, README)
re/wine/       (gitignored) the Wine prefix: never commit it
re/bench/      (gitignored) the bench's reference renders, runs and baseline: never commit them
re/extracted/  (gitignored) CD contents in cd/, the installed program in prog/
```

## Commands
- `make run` builds and launches the app, extracting the CD first if needed. `make help` lists all the targets (extract, test, lint, decompile…). The app finds data via `--data <dir>`, `$VYBE_DATA`, the default user library, then `./re/extracted`.
- `vybe3d import [SOURCE] [--to DIR]` builds the user library (default `~/.local/share/vybe3d/library`;
  the app looks there after `--data`/`$VYBE_DATA`). README.md is the user-facing doc and CONTRIBUTING.md the
  clean-room rules: keep both accurate when behaviour changes.
- `vybe3d scene.vybe` opens a project, `vybe3d scene.br3` a Bryce scene (unsaved; Save makes a project);
  other files on the command line are imported as layers. `vybe3d X.br3 --export out.png --size 640x480 --render`
  ray traces a scene for comparing with Bryce's render.
- `vybe3d --sky "<preset name>" --face-sun` opens with that sky selected and the camera framed like Bryce's
  preset previews, so the viewport can be compared with the thumbnail shown in Properties.
  `vybe3d --material "<preset name>" [files…]` does the same for a material (on the files, or a new sphere).
- Native file dialogs go through the xdg portal (GNOME draws them on Wayland), so they can't be scripted here:
  test the code behind them via `--export` or a temporary hook, and remove the hook before committing.
- Screenshots on GNOME Wayland: run the app with `env -u WAYLAND_DISPLAY` (XWayland), find the window with `xwininfo -root -tree`, and capture it with `import -window <id>` into the scratchpad. Never commit screenshots.
- glam 0.34 moved the camera matrices: `glam::camera::rh::{view::look_at_mat4, proj::directx::*}` (directx = 0..1 depth, which is what wgpu uses).
- egui 0.38 API notes: `App::ui(&mut self, ui, frame)` (not `update`), `egui::Panel::left/right/top(..).show(ui, ..)`, and `CentralPanel::default().show(ui, ..)`. Custom GPU drawing goes through `egui_wgpu::Callback::new_paint_callback` (see `renderer.rs`).
- Build: `cargo build --workspace`. Test: `cargo test --workspace`.
- Lint: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check`.
- Accuracy: `make bench` (`ARGS="run --quick storm"` for one case, quickly). Run it for any change that
  could affect rendering; the user watches the page live, so don't pass `--no-open` when they're there.
  Report the suite means and anything worse than its baseline; `accept` a new baseline only when the
  change in scores is understood.
- Extract the CD: `cargo run --release -p vybe-tools -- extract Bryce3DCD.iso re/extracted`.
- Decompile specific addresses (creates functions Ghidra missed, e.g. vtable-only methods): `re/ghidra/decompile_at.sh "Bryce 3D.exe" out.c <hexaddr>…`
- Decompile: `re/ghidra/analyze.sh [binary…]` writes `re/ghidra/out/<binary>/{decompiled.c,strings.txt}`. Ghidra and JDK 25 live in `~/tools` (no sudo needed); override with `GHIDRA_HOME`/`JAVA_HOME`.
- Tests that need CD data read `VYBE_ISO` (default `./Bryce3DCD.iso`) or `re/extracted/`. If neither exists they **skip** without failing, so CI passes without the CD.

## Tests for every change (REQUIRED)
Every feature that is added, changed or removed comes with tests in the same change. The maintainer cares about this as much as the legal check, so don't treat it as optional.
- **Added:** write tests that cover the new behaviour: the normal case, edge cases, and bad input (parsers and file readers must return errors, never panic).
- **Changed:** update the existing tests to the new behaviour and add tests for what's new. Don't delete or loosen a failing assertion just to make it pass. If the old expectation was wrong, say so.
- **Removed:** delete the tests that only covered the removed feature. Where it matters, add one that checks it's really gone (e.g. an old option is rejected, an old file still loads).
- **Bug fixes:** add a test that fails without the fix.
- **Hard-to-test code** (UI, GPU, threads, native dialogs): move the logic into plain functions and test those (e.g. `export::parse_size`, `export::write_png`). Then exercise the rest for real, via `--export`, screenshots, or a temporary hook that is removed before committing. Report which parts were only checked by hand.
- Tests live next to the code (`#[cfg(test)] mod tests`) or in `crates/<crate>/tests/`. Tests needing CD data skip without it (see Commands). Tests write only to temp directories.
- Before reporting a feature as done, run `cargo test --workspace` and the lint commands, and state the result.

## What we know about the original
- `Bryce 3D.exe` is the main app. `Axiom.dll` implements the **CCmF "Universal Composite File Management System"** container (MetaTools, 1995). The `amber*.dll` files are realtime preview backends (krn/d3d/ogl/s3d/sgi). Plugins are in `prog/Plugins` (`.bro` importers for 3DMF/3DS/DXF/OBJ, `.bri`/`.brm` exporters).
- **Every proprietary file is a CCmF container** (decoded: `docs/formats/ccmf.md`, all 169 CD files parse): `.br3` scenes, `.mat` materials, `.obp` object/terrain libraries, `.bsk` skies, `.brt` (presets), `.tme`, and the UI resources `prog/Data/*.dat`. Resource payloads are per-class serializations. They all start with a 0x108-byte object header whose first word is the byte order (LE `1` = Windows; Mac files are big-endian, so swap each field by its own width). Then come versioned blocks, one per class in the inheritance chain.
- RE recipe for a class (worked for the sky): find the type-name string → its registration call `FUN_005292e0(.., "C3dX", creator)` → the creator `new`s the object and sets the vtable. Read the vtable with a small PE reader. Slot 11 (+0x2c) is the writer (object offset → file offset), slot 10 the reader (per-field byte flips give the field types), slot 16 (+0x40) the animation-channel switch (channel index → object offset and type: `FUN_0051eed0` = f64, `FUN_0051f090` = RGB f32×3, `FUN_0051f2a0` = f64×3 vector). Channel names come from the `Xxx_e*` string-pointer table.
- The `*.rsrc` files beside CD files are Mac resource forks (Finder type/creator, e.g. `Bbsk`/`Bry3`). They carry no payload we need.
- The functional spec is `re/extracted/cd/Bryce 3D User Guide/*.pdf`. Ignore DirectX5, the `.acv/.mpd/.uc/.csp/.sbk` driver files, and the third-party installers.

## Current state (2026-12-29)
- Material references are the lab's own picture of all 388 installed presets (`make bench
  ARGS="refs materials"`; docs/formats/preview.md).
- Accuracy by `make bench` (score, docs/testing.md; not the older, lenient pixel figure): scenes
  96.3 mean, 97.2 median (52 trusted; `Et eggs` is flagged, its Wine reference is the odd one out,
  docs/formats/scene.md), materials 99.5 (median 99.7), textures 100.0 (all 194). Texture
  references are the user's own Bryce's evaluator (`make bench ARGS="refs textures"`,
  re/texture-oracle): many CD thumbnails are older than their preset.
- The bench samples as Bryce does (`vybe_render::adaptive`, docs/formats/shading.md "Sampling");
  with exact sample points, differences in fine grain (bumps, noise) show at full strength.
- Goal (the maintainer's): every case at 95 or better. Don't loosen the metric to get there.
  19 cases are under 95. Known gaps: `Busy Marble` (its colour depends on what Bryce evaluated
  before, docs/formats/texture.md), `Space Base Map II` 91, scenes `Et eggs`, `Storm` 92, `sulfur planet` 90.
  Cylinders, cones and tori are still traced as meshes (spheres are exact).
- Reverse engineer before fitting: trace Bryce under Wine (`winedbg`, breakpoints in the
  renderer) and compare values at the same points; that found every recent fix.
- Not done: stars, 3DS/3DMF import, CI.
- A new computer needs the CD again (`make extract`) and, for reference renders, Bryce under Wine
  (re/bryce-wine/README.md, then `make bench ARGS="refs render"`; `refs textures` needs only gcc): none of that is in git.
- Run tests without `--release` too: overflow and egui checks only happen in debug builds.

## Conventions
- Rust edition 2024, stable toolchain. Workspace lints forbid `unsafe_code`, so ask before adding a crate-level exception.
- Errors: `thiserror` in libraries, `anyhow` in binaries. Parsers must never panic on bad input: bounds-check everything and return errors.
- No magic numbers for things someone would tune: name them where they belong, with a doc comment.
  UI colours, type sizes, spacing and sizes go in `ui/theme.rs` (by role, e.g. `theme::TEXT_MUTED`,
  never `from_gray(180)` inline); camera limits on `vybe_core::camera::Camera`; mouse feel in
  `viewport.rs`'s `controls`; scene defaults in `vybe_core::scene`. Geometry, icon drawing, shader
  maths and test values stay inline, where a name would only hide the number.
- Archive paths go through `safe_join` (no `..` or absolute paths) before they touch the filesystem.
- Keep dependencies lean and pure-Rust where possible, so cross-compiling stays easy.
- When you reverse engineer a format, document it in `docs/formats/<fmt>.md` first, citing field offsets and the evidence for them. Then implement it, with round-trip/parse-all tests over every CD file of that type.

## Roadmap
0. Bootstrap: toolchain, git, extraction. **Done.**
1. Reverse engineering: the CCmF container → `.bsk` → `.mat`/`.brt` (Deep Texture Editor model) → `.obp` (terrains/objects) → `.br3` scenes. Then the algorithms: noise, terrain, erosion, sky/atmosphere.
2. Core engine crates and the CPU renderer, with golden-image tests.
3. The egui/wgpu editor app: docking UI, viewport, gizmos, editors, asset browser.
4. Parity: render all sample scenes, add animation, video export, CI on all three OSes, and packaging.
