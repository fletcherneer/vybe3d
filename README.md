# vybe3d

**An open-source 3D landscape editor, written from scratch in Rust, that opens the files of
Bryce 3D (1997).**

> [!WARNING]
> **Work in progress.** vybe3d is early and changing fast, so expect missing features, rough
> edges and file-format changes. It isn't ready for real work yet, but you're welcome to try it
> and follow along.

vybe3d aims to be a modern, cross-platform take on the classic landscape app: sculpt terrains,
pick skies, place objects and render scenes, with today's controls. It reads Bryce 3D's file
formats, so the skies, models and terrains from **your own** Bryce 3D CD work in it.

vybe3d is an independent project. It contains **no Bryce code or content** and isn't affiliated
with or endorsed by the makers or owners of Bryce. See [Legal](#legal).

## Status

What works today:

- **Skies:** all 147 sky presets from the Bryce 3D CD, plus a sky editor for colours, haze,
  clouds and the sun
- **Materials:** all of the CD's material presets in the Library, with Bryce's own previews;
  click one to put it on the selected object, then adjust its colour, shine, reflection and
  transparency in Properties. They are grouped under our own headings, all open, with
  buttons to jump between them; skies are one grid. Hovering a material made for cloud or water
  planes, or for volumes, says so, and the status line notes when a material is on something it wasn't made for
- **Textures:** the procedural textures in Bryce's materials are drawn in the viewport (colour,
  ambient glow, highlight colour, bumps and see-through patterns like clouds). Most of the CD's textures match Bryce's
  own previews closely; the few that convert between colour spaces still differ. The viewport softens very fine detail
- **Your own pictures:** put a PNG, JPEG or BMP image on any shape, model, terrain or plane, with
  **Add picture…** in Properties. Wrap it around the shape or lay it flat, choose how many times
  it repeats, and cut away its transparent parts. It shows in the viewport and in renders.
  Materials that come with picture textures draw theirs too
- **Shapes and models:** built-in primitives, the CD's models (including its libraries of
  ready-made objects, which move as one) and terrain maps, and your own
  OBJ, DXF and greyscale TIFF files
- **Infinite planes:** ground, water and cloud planes that run to the horizon, from Shapes →
  Infinite planes. A cloud plane starts with a Clouds & Fogs material and casts soft cloud
  shadows in ray-traced renders; a ground plane takes over from the default ground. Set their
  height in Properties (they aren't picked or dragged in the viewport, so clicking the ground
  still deselects and dragging it still orbits)
- **Terrains:** height maps become smooth surfaces, rebuilt at twice the picture's
  resolution so coarse maps don't come out jagged
- **Terrain Editor:** Terrains → New terrain, or Edit terrain… on any terrain (yours, the CD's
  or one in a Bryce scene). Paint on its height map (raise, lower, paint a height, smooth), or
  use one-click effects (fractal, ridges, mounds, spikes, erosion, terraces, edge shapes and
  more), cut away heights above or below a level, change the resolution (16 to 1024) or take
  the heights from a picture. The effects are vybe3d's own and don't match Bryce's exactly
- **Layers:** show/hide, lock, reorder, rename, duplicate and delete
- **Undo and redo:** for layers, material and sky edits; a drag or a typed name is one step
- **Projects:** save and open `.vybe` files, with Open Recent, Save As and Revert
- **Viewport:** a real-time preview with shadows (not Bryce's renderer)
- **Ray-traced rendering:** Render → Render (Ctrl+R) ray traces the view on the CPU using
  Bryce's shading, appearing in tiles from the middle outwards: highlights, reflections, glass that bends light, see-through shadows and
  textured channels. Cloud, fire and smoke materials fill their object (the live view shows
  it solid), and light-beam materials show shafts of light from the sun and visible lamps. Esc goes back to the live view. Tested against Bryce's own material previews
  and close to most of them. Radial lights and spotlights from Bryce scenes light the render
  (vybe3d can't add lights itself yet). Cloud layers use the sky's own cloud textures, and cast shadows where the sky says to. The sky, haze
  and fog follow Bryce's formulas, with its moon (using the
  picture from your CD) and the rings around the sun and moon. Stars, soft shadows and blurred
  reflections aren't done yet
- **Material Lab:** edit every channel of an object's material (colours, shine, reflection,
  transparency, bumps, volume settings), choose which channels a texture drives, and watch a
  ray traced preview. Your changes are saved in the project
- **Texture editor:** change the noise, filters and colours behind a material's textures, in up
  to three blended layers, or make new ones
- **Image export:** save the view as a PNG at up to 8K, ray traced or preview quality, from
  File → Export Image… or the command line, with a live preview and Cancel while it renders
- **Examples:** File → Open Example lists the sample and tutorial scenes from your imported CD
- **Preferences** (Edit → Preferences…, Ctrl+,): the graphics card for the viewport, how many
  processor threads renders use, anti-aliasing and shadow quality, camera speeds and directions,
  autosave, export folder and size, library location, light or dark theme (following the system
  by default), interface size and undo steps. View menu
  choices are remembered
- **Crash recovery:** unsaved work is copied aside every few minutes, and offered back if vybe3d
  didn't close properly
- **Progress:** opening files, adding models and reshaping terrains run in the background, with a
  bar at the bottom when they take more than a moment
- **Bryce scenes (early):** File → Open reads Bryce's `.br3` scene files: shapes, groups,
  terrains, water slabs, radial lights and spotlights, materials and their procedural
  textures, picture textures (how they wrap a shape is close but not exact), imported meshes,
  the sky and the camera Bryce renders from. Objects that cut cracks into the ground show as
  holes in ray-traced renders; the live view only shows such an object while it's selected. The status line says if anything was left out. A
  project saved from a scene in your library links to its terrains, meshes, textures and
  pictures there; from a scene anywhere else it keeps copies. Many of the CD's example scenes
  render close to Bryce's own renders of them, and others still differ visibly
  ([how that's measured](docs/testing.md))

Still to come, roughly in this order:

- Importing 3DS and 3DMF models, which Bryce could
- Saving your own materials to the library, and the rest of the texture editor
- The other volume material (shapes cut from solid textures)
- The rest of the Terrain Editor: zooming into part of a map, colour mapping and animation
- The rest of the renderer: stars, lights, soft shadows, anti-aliasing options
- Animation and video export
- macOS and Windows builds

vybe3d is developed on Ubuntu Linux. macOS and Windows should build, but haven't been tested.

## Downloads (coming soon)

Ready-to-run releases for Windows, macOS and Linux are on the way. You'll be able to download
vybe3d and run it straight away, with no Rust, compilers or other developer tools to install.
Until then, you can build it from source (below).

## Building from source

You need [Rust](https://rustup.rs) (stable) and a GPU driver with Vulkan, Metal or DirectX 12.

```sh
git clone https://github.com/fletcherneer/vybe3d.git
cd vybe3d
cargo install --path crates/vybe-app   # installs the vybe3d command
vybe3d
```

To run without installing: `cargo run --release -p vybe-app`.

## Getting the Bryce assets

vybe3d works without any Bryce content: you can use the built-in shapes and your own models.

The skies, models and terrains that came with Bryce 3D are copyrighted, so **vybe3d doesn't
include or download them**. If you own the Bryce 3D CD, vybe3d can copy them from your disc into
a private library on your computer.

**Only import from a disc you own, or from an image you made of it yourself.** Please don't
download Bryce disc images, and don't share your library.

### In the app

Choose **File → Import Bryce 3D CD…**. vybe3d looks for the disc in your drives and offers to
import it, or you can pick a disc image (**Choose Disc Image…**) or the disc's folder
(**Choose Folder…**). It checks that it's the Bryce 3D CD, copies about 400 MB, and loads the
library straight away.

### From the command line

Put the Bryce 3D CD in the drive and run:

```sh
vybe3d import
```

vybe3d finds the disc, checks that it's the Bryce 3D CD, and copies about 400 MB. If it can't
find the disc, tell it where to look:

| System  | Command |
|---------|---------|
| Windows | `vybe3d import D:\` (use your CD drive's letter) |
| Linux   | `vybe3d import /media/$USER/BRYCE3D` or `vybe3d import /dev/sr0` |
| macOS   | `vybe3d import /Volumes/BRYCE3D`, or use a disc image (below) |

Or import a disc image:

```sh
vybe3d import path/to/Bryce3DCD.iso
```

### Making a disc image

To make an image of your own disc (for example, to import on a computer without a CD drive):

- **Linux:** `dd if=/dev/sr0 of=Bryce3DCD.iso bs=2048 status=progress`
- **macOS:** in Disk Utility, choose *File → New Image → Image from "BRYCE3D"* and set *Format*
  to **DVD/CD master**. Import the `.cdr` file it makes, e.g. `vybe3d import ~/Desktop/BRYCE3D.cdr`.
- **Windows:** use any disc-imaging tool that saves an `.iso`.

### Where the library goes

| System  | Location |
|---------|----------|
| Linux   | `~/.local/share/vybe3d/library` |
| macOS   | `~/Library/Application Support/vybe3d/library` |
| Windows | `%APPDATA%\vybe3d\library` |

vybe3d finds it there automatically. To use another folder, import with
`vybe3d import --to <folder>` and start vybe3d with `vybe3d --data <folder>`.

A few things to know:

- The disc's third-party installers (DirectX, Acrobat Reader, QuickTime) are left out, because
  vybe3d doesn't need them.
- The import only writes into an empty folder or an existing vybe3d library.
- Running it again refreshes the library.

### Sharing your projects

`.vybe` files **link** to the Bryce models, terrains and scene textures they use instead of
copying them in. The exceptions are what you've edited. The project stores an edited terrain's
heights and an edited texture's settings, so if either started as one of the CD's, what you share
is your reworked copy of it.
A project saved from one of the CD's scenes still holds that scene's layout and settings.
Anyone who opens your project sees those assets only if they've imported their own CD;
otherwise boxes stand in for them. Your own models and pictures are stored inside the project. So are the terrains, textures and
pictures of a `.br3` scene opened from outside your library (from the CD itself, say), so
open the CD's scenes from your library if you mean to share the project.

A project does include its sky's and its objects' material settings (a few dozen numbers each,
as Bryce's own scene files did) and a small preview image. Bryce's material preview pictures
and textures stay in your library.

## Using vybe3d

The window has four parts:

- **Library** (left): click a shape, model, terrain or sky to add it, or a material to put it
  on the selected object. Every item shows a picture; hover a model or terrain to see it
  larger.
- **Layers** (bottom right): drag to reorder, click the eye or lock, double-click to rename, and
  right-click for more. The sky is always the bottom layer.
- **Properties** (top right): edit the selected layer or the sky.
- **Viewport** (centre): your scene.

### Viewport controls

| Action | Control |
|--------|---------|
| Orbit | Drag |
| Move an object | Drag it (hold Shift to move it up or down) |
| Pan over the ground | Ctrl+drag (or hold Space and drag), right-drag or middle-drag |
| Raise or lower the view | Hold Shift while panning, or Shift+↑ / Shift+↓ |
| Zoom | Scroll |
| Orbit / pan from the keyboard | Arrow keys / Ctrl+arrow keys |
| Frame the selection | F |
| Delete | Del |
| Duplicate | Ctrl+D |
| Undo / redo | Ctrl+Z / Ctrl+Shift+Z |

### File shortcuts

| Action | Shortcut |
|--------|----------|
| New | Ctrl+N |
| Open | Ctrl+O |
| Save | Ctrl+S |
| Save As | Ctrl+Shift+S |
| Export Image | Ctrl+E |
| Render (ray traced) / back to the live view | Ctrl+R / Esc |
| Import a model | Ctrl+I |
| Quit | Ctrl+Q |

You can also drop models, `.vybe` projects or Bryce `.br3` scenes onto the window.

### Command line

```sh
vybe3d scene.vybe                # open a project
vybe3d "Lava lake.br3"           # open a Bryce scene from your CD
vybe3d model.obj terrain.tif     # start with these files as layers
vybe3d --material "Polished Gold"   # a sphere in that material, to compare with Bryce's preview
vybe3d scene.vybe --export view.png --size 3840x2160   # render to an image and quit
vybe3d scene.vybe --export view.png --render            # the same, ray traced
vybe3d --help                    # list all options
```

## Legal

*A summary of how the project is run, not legal advice.*

- **No affiliation.** vybe3d is an independent, non-commercial open-source project. It isn't
  affiliated with, endorsed by or sponsored by MetaCreations, Corel, DAZ 3D or anyone else who
  owns or has owned Bryce. "Bryce" and "Bryce 3D" are trademarks of their respective owners and
  are used here only to say which files vybe3d can open.
- **No Bryce content.** This repository and vybe3d's releases contain no code, artwork, presets,
  models, textures, documentation or other material from Bryce or its CD. Users supply their own
  legally obtained copy, and `vybe3d import` copies from it to that user's computer only.
- **Clean-room, for interoperability.** vybe3d's code is original (apart from the open-source
  parts credited under [License](#license)). Bryce's file formats were
  studied only so vybe3d can read files users already own, and the notes in
  [`docs/formats`](docs/formats) describe them in our own words. The few small data tables
  Bryce needs at runtime (such as the texture noise tables in its program file) are read from the
  user's own copy, not stored in this repository.
- **Your library is yours alone.** Don't redistribute your imported library or images of the
  Bryce CD.
- **Concerns?** If you hold rights in Bryce and have a concern about this project, please open an
  issue or contact the maintainer. It will be dealt with promptly.

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first: it explains the
rules that keep the project clean.

Working on file formats needs the full CD extracted. Put your image at `./Bryce3DCD.iso` (git
ignores it) and run `make extract`, or `make run` to extract and launch. `make help` lists the
other tasks.

## License

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option. This covers vybe3d's own code and documentation
only. It grants no rights in Bryce or its content.

One file is not ours: the decompressor in `crates/vybe-is3/src/blast.rs` is a Rust port of
Mark Adler's `blast.c` from zlib and stays under the zlib license, whose notice is kept in that
file. Third-party Rust crates that vybe3d uses are under their own (permissive) licenses.

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion
in vybe3d, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
