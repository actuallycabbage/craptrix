# Craptrix architecture

A tinker-friendly pixel mapper: takes live video from Syphon or NDI (Spout is planned, along with Windows), projects it into a scene, averages the colour over each fixture pixel's real area on the GPU, and sends the result over Art-Net or sACN.

## 1. Decisions at a glance

| Area | Decision | Why |
|---|---|---|
| GPU | `wgpu` with WGSL shaders | One codebase and one shader language on Metal, DX12 and Vulkan |
| Platform-specific code | Only in the texture-sharing layer | Syphon and Spout are OS-specific, so this part can't be avoided |
| Scene | 3D world space in metres from day one, 2D editor first | Zones and 3D views can be added without changing the data model |
| Sampling | Mip chain plus up to 64 taps over the pixel's footprint | A single mip lookup is wrong for long, thin or rotated pixels |
| Zones | One compute dispatch per zone, blended into one buffer | Any number of sources, with no non-portable GPU features |
| Patch | Editable model compiled into flat arrays | Patching can be sophisticated while the per-frame work stays simple |
| Colour and DMX packing | CPU | Cheap at this scale, easy to test and easy to hack on |
| UI | `egui`, separate from a headless engine | The engine can run without a window, and never waits for one |

## 2. Data flow

```text
 Syphon / Spout / NDI / test pattern
            |
            v
   [ Ingest ]  copy to our own texture, decode to linear light, build mips
            |
            v
   [ Sample ]  compute: one dispatch per zone      <-- pixel buffer, zones
            |
            v
   [ Readback ]  ring of 3 staging buffers
            |
            v
   [ Colour + pack ]  CPU: calibrate, RGB -> RGBW etc., 8/16 bit  <-- pack ops
            |
            v
   [ Output ]  Art-Net / sACN, paced

 Patch model --compile--> CompiledPatch { pixel buffer, pack ops, universes }
```

The patch compiler is the boundary between the two halves. Everything above it can grow in complexity; the frame loop only ever sees flat arrays.

## 3. Workspace

```text
crates/
  craptrix-core/     scene, patch model, compiler, colour, project files. No GPU or OS code.
  craptrix-gpu/      ingest, mips, sampling, readback, WGSL shaders
  craptrix-source/   VideoSource trait; Syphon, Spout, NDI and test-pattern implementations
  craptrix-output/   Art-Net and sACN encoding, sockets, pacing, discovery
  craptrix-gdtf/     GDTF files to profiles
  craptrix-app/      engine loop, egui interface, headless mode
profiles/            fixture profiles (TOML)
```

`core` is pure Rust, so patching logic can be tested without a GPU or lights.

## 4. Video input

```rust
pub trait VideoSource: Send {
    /// Takes in the newest frame if there is one. Never waits for the sender.
    fn update(&mut self, ingest: &Ingest) -> Result<FrameState, SourceError>;
    fn texture(&self) -> Option<&SourceTexture>;
}

pub enum FrameState { New, Unchanged, Disconnected }
```

We always copy into our own texture as part of decoding it. That means a sender that resizes, stalls or quits can't affect a frame in progress.

**macOS:** `syphon-core` receives the frame, and we wrap its Metal texture directly as a wgpu texture for the ingest pass to read. We avoid `syphon-wgpu`: by default (0.4.3) it copies on a second Metal queue without making wgpu wait, so frames could be read before they are complete.

A crashed sender is never announced by Syphon and still looks connected. `SyphonSource` switches when its sender has been silent for a second and a new one with the same name has appeared.

**Windows:** Spout shares D3D11 textures, so getting one into wgpu's DX12 backend needs a bridge:

1. Receive on a small D3D11 device created on the same adapter as wgpu.
2. Copy into a shareable texture that we own.
3. Open that on wgpu's D3D12 device and wrap it with wgpu-hal's `texture_from_raw`.

Two fallbacks exist: `spout2-rs` can deliver CPU pixels, which are slow but simple, and wgpu-hal's Vulkan backend has `texture_from_d3d11_shared_handle`.

**NDI, on any platform:** frames arrive in ordinary memory, so they have to be uploaded.

- A thread per source waits for frames, uploads them, decodes them, builds their mips and keeps only the newest. The engine only samples. Uploading from the engine instead made every 4K frame late.
- The GPU has one queue, so a frame being prepared can still hold up the engine. The thread therefore holds back any frame that couldn't be ready by the next tick until that tick is over. Together these took late 4K frames from about 20% to under 1%.
- We ask for RGB rather than NDI's native YUV, which would be half the size. NDI's YUV matrix depends on the picture's size and its range isn't documented, so its own conversion is the safe one.
- The library is loaded when first needed, since we can't ship it without taking on NDI's licence terms, and most people won't need it. The handful of C declarations we use are written out by hand in `ndi/library.rs`.

**Always available:** a test-pattern source (gradients, moving bars, solid colours, checkerboard). It allows development on any OS and is useful on site.

Each source also carries orientation, alpha and colour-encoding settings, since senders disagree on all three.

On signal loss, a source can hold the last frame, fade to black, or go black immediately.

## 5. GPU sampling

### Ingest and mips

- Decode to linear light and store as `Rgba16Float`. Averaging gamma-encoded values makes mixed areas too dark.
- Build the full mip chain with render-pass downsamples. Odd dimensions (1080 -> 540 -> 270 -> 135 -> 67) need a weighted 3-tap filter, otherwise the lower mips drift.
- Skip this step when the source frame hasn't changed.

### Pixels have area

Each pixel is an oriented rectangle in world space:

```wgsl
struct Pixel {
    center: vec4f,  // xyz in metres
    half_u: vec4f,  // centre to edge along local width
    half_v: vec4f,  // centre to edge along local height
}
```

For each zone, the shader transforms all three into UV space, giving a parallelogram that handles rotation, non-square pixels and projection angle. Then:

1. Measure both footprint axes in texels.
2. Divide the footprint into a grid of roughly square cells, up to 64. A square pixel gets 8x8; a long batten cell may get 64x1.
3. Take one trilinear sample per cell, with the mip level chosen from the cell size.
4. Average the samples. Taps outside the zone count as transparent, so fixtures straddling an edge fade correctly.

Mips do most of the averaging, and the taps correct the shape. The tap limit is a quality setting; 64 came from measuring against a brute-force average, where 16 was badly wrong on thin diagonal pixels. Extremely elongated pixels that exceed it will blur slightly across their short side.

### Zones

```rust
pub struct Zone {
    pub source: SourceId,
    pub crop: Rect,              // region of the source texture
    pub transform: Transform3,   // where the zone sits in the world
    pub size: Vec2,              // metres
    pub projection: Projection,  // Planar at first; cylindrical etc. later
    pub filter: FixtureFilter,   // all, groups or tags
    pub blend: BlendMode,
    pub opacity: f32,
    pub order: i32,
}
```

Zones run in order, each as its own dispatch blending into a shared accumulation buffer. This avoids texture binding arrays, which aren't available on every backend. Version 1 has one full-canvas zone going through this same path.

Moving a zone only updates a uniform, so zones can be animated later without recompiling the patch.

## 6. Patching

The main idea is to keep four things separate that many tools merge:

| Concept | Answers | Example |
|---|---|---|
| **Profile** | What is this fixture? | 1 m bar, 60 RGBW pixels, GRBW order |
| **Placement** | Where is it? | 2 m up, rotated 45 degrees |
| **Address** | Which universe and channel? | 3.101, typed or suggested |
| **Node** | Where does a universe go, and as what? | Universe 3 to 10.0.0.5, as Art-Net 0 |

You can then rearrange the stage without repatching, or swap a node without touching the patch.

### Profiles

```toml
# profiles/bar-60-rgbw.toml
[[modes]]
components = ["g", "r", "b", "w"]
bit_depth = 8
response = "linear"          # or "srgb", or { gamma = 2.2 }
layout = { type = "line", count = 60, pitch = 16.67, pixel_size = [16.67, 12] }   # mm
```

- Layouts: line, matrix (with serpentine and start-corner options), ring, and explicit pixel lists for odd shapes.
- Modes can include fixed channels before and after the pixels, such as a master dimmer: `255`, or `{ name = "Dimmer", value = 255 }`.
- Pixel order in the data is independent of physical position.
- White is the part that red, green and blue have in common, and is taken out of them.
- Points are `[x, y]`, or `{ at = [x, y], size = [w, h], rotation = 30 }` where they differ.

**GDTF import** turns a file into this format once, after which it is a profile like any other.

- Pixels are the longest row of channels with the same colours, one set for each part of the fixture. A colour for the whole fixture only counts if there is nothing finer.
- Positions are flattened to a view straight at the light, with pan and tilt at rest. Each row of a GDTF matrix starts with an axis, so its rotation is the transpose of what the specification seems to say. The official library reads it like that too.
- Sizes come from the lens model, or else from the beam radius.
- Other channels are held at the file's defaults, except that dimmers and shutters are opened, colour mixing is set to follow the pixels, and lights that aren't pixels stay dark.
- Not supported: other channels in between pixels, more than one address, coarse and fine channels that are apart, and CMY.

### Placement

- A scene tree of groups and fixtures with inherited transforms.
- **Every light is a fixture of its own, and arrangements belong to groups.** "In a circle, 3 m radius" stays editable, and each fixture in the group takes a numbered spot. Its own position and rotation are small changes from that spot, so one-off adjustments, swaps and gaps all survive a new radius. An earlier design had arrays that repeated one fixture, which made exactly those things awkward.
- Regrouping never changes an address.
- Tags, used by zone filters and bulk selection.

### Addresses

```text
Fixture: 3.101, flipped or not
Node (protocol, IP, offset): [universe, universe sent as another number, ...]
```

Every fixture has its own address, as in grandMA3's patch, on one list of universes for the whole rig. These are virtual: nodes pick from them and give them the numbers used on the network. A node without a list of ports gets them all. Universes that end up with the same number at the same address are merged, highest level first, rather than sent in turns.

- Filling in addresses one after another is something the editor does once, not a rule that is stored. So moving one fixture never moves another. An earlier design worked addresses out from chains of fixtures, which made patching a single one indirect.
- A fixture may run on over several universes. A pixel doesn't straddle the boundary unless told to, which gives 170 RGB pixels per universe.
- A fixture without an address is placed and sampled, but not sent.

### Status

Built: everything above except tags and zone filters. The project is a TOML file that reloads when saved, `edit` opens it in the 2D editor, and `monitor` draws the rig from live Art-Net or sACN.

### Editor

The file's text is the only state. Each edit changes the TOML in place, keeping comments and layout, and everything else is rebuilt from it. Profiles are files of their own, handled the same way, with one undo history and one save for all of them. Undo is a list of earlier texts, so new kinds of edit get it for free, and what is on screen can't drift from what will be saved. Fixtures are placed even when the patch has errors, so they can still be seen and fixed.

Built: placing fixtures from the stage, moving, rotating, resizing, copy and paste (as project text), arranged groups, zones, sources, profiles, the patch sheet, universes as grids to drag fixtures about on and as a list, inserting many fixtures at once, live conflict checks, identify, undo.

Worth adding:

- Identify a port or universe, or chase through fixtures by address, to verify cabling
- Multipatch: one fixture at several addresses
- Bulk edit with ranges and expressions, such as `x = i * 0.5`
- CSV import into the sheet

**Workspaces.** Patch, Stage, Video, Show and Profiles, one at a time, each with its own panels. Patch covers all of the way from a fixture to a node: the sheet, universes and nodes.

- Each thing has one home. A zone can't be dragged by accident while placing fixtures, and nothing in Show changes the rig except master brightness.
- Fixtures and groups are one selection, zones and sources another, and profiles a third. Each waits while the others are in use. Patch has no groups, so a selected group turns into its fixtures there.
- Every problem that compiling finds carries what it is about (`Subject`), so that the editor can go there. The core knows nothing of workspaces.
- Which workspace a project was last in is about the person, so it is kept in `~/Library/Application Support/Craptrix/workspaces.toml` and not in the project.
- Blackout swaps in a patch with every pixel's gain at zero, made from the last one that worked. So it works while there are errors, and nodes still get data.

### Compiling

```rust
pub struct Patch {
    pub pixels: Vec<Pixel>,            // goes to the GPU as is
    pub zones: Vec<(String, Zone)>,
    pub universes: Vec<u16>,           // our own numbers, with constants and pack ops
    pub outputs: Vec<Output>,          // per node: which universes, under which numbers
    pub segments: Vec<Segment>,        // the addresses, for people
    pub warnings: Vec<Diagnostic>,
}
```

A project with errors never replaces a running patch, and all of its errors are reported together. Universes that leave the patch are sent black, so nodes don't hold a stuck look.

Edits recompile in the background and swap in atomically at a frame boundary. Every GPU frame keeps a reference to the patch it was sampled with, so an in-flight readback is never packed with a newer patch.

## 7. Colour and packing

Per pixel, on the CPU:

```text
linear RGB -> fixture calibration -> emitter mix (RGB, white, amber, UV...)
           -> master dimmer -> response curve -> 8/16 bit -> channel order
```

The response curve matters. Fixtures with linear PWM should receive linear values, while fixtures that apply their own gamma should receive encoded ones. Setting `response = "srgb"` approximates the look of tools that pass video values straight through.

Extra LEDs are modelled by their linear sRGB colour. In a fixed order, whites first, each takes over as much of the light as it can make alone, and red, green and blue make the rest. The sum is always the colour asked for, and levels change smoothly with it. The LED colours are typical values, so a later step is letting a profile give measured ones. UV has no colour in video, so it follows violet and is left out of the sum.

Optional temporal dithering can later reduce low-brightness stepping on 8-bit fixtures.

## 8. Output

- **Rate:** 40 fps by default, configurable. A full DMX512 universe tops out around 44 Hz; pure Ethernet pixel controllers may accept more.
- **Clock:** free-running by default. A lock-to-source mode (such as 60 fps in, 30 out) avoids uneven motion.
- **Addressing:** a node with an address gets unicast. One without goes to everyone: multicast for sACN, broadcast for Art-Net, once per network and once to this computer. Networks are looked up every two seconds, so cables can be plugged in mid-show. Every universe is packed once, and each `Output` then picks its own and renumbers them, so sending one to several nodes costs no more sampling. Clashes are checked on the network numbers.
- **Art-Net:** unicast and broadcast. Later: ArtSync, sent once to everyone after all of the nodes have their data, or a wall split over two nodes still tears.
- **Discovery:** ArtPoll every 2.5 seconds, only while the nodes in Patch or the Show workspace are open, or while sending to an Art-Net node with an address. It listens on this computer's own addresses, for Art-Net 4 nodes that reply directly, and on the broadcast addresses, for older ones. It never shares the port by force, as that would take packets from whoever has it. sACN has a way to list sources, but none to find receivers.
- **sACN:** multicast or unicast, priority, and stream termination when a universe is dropped or the show ends. Later: universe sync.
- **Pacing:** spread packets slightly rather than sending one large burst, which cheap nodes and switches can drop.
- **Interface selection:** automatic, or one named network, since show machines often have several.
- **Unchanged data:** resent periodically so receivers don't time out.

Write the DMX packet encoders in-house. They are small, fixed layouts, and owning them gives control of pacing and allocation. The tests check Art-Net against the `artnet_protocol` crate and sACN against a packet that Wireshark has decoded.

For scale, sACN at 44 Hz uses roughly 0.25 Mbit/s per universe, so 100 universes (17,000 RGB pixels) is about 25 Mbit/s.

## 9. Threads and timing

| Thread | Work |
|---|---|
| Main | Window, egui, OS event loop |
| Engine | On each tick: take in a frame, sample it, read back, colour and pack |
| Output | Sends the newest result 10 ms after each tick (half a frame above 50 fps) |
| Background | Patch compilation, discovery, file access |

- The UI sends commands to the engine and reads snapshots. A slow UI must never stall output.
- The engine keeps only the newest completed frame and never builds a queue, so latency can't creep up.
- If a frame isn't ready in time, the output thread repeats the last one. Sending stays even when the GPU is busy.
- Both threads need macOS real-time scheduling. Ordinary threads were measured waking 4 to 5 ms late.
- The engine and the window each have a wgpu device of their own, and previews go across as ordinary pictures of at most 1024 pixels. Sharing one device saves that copy but crashes: wgpu refuses to resize a window while another thread submits work.
- Closing the window, Ctrl-C and Cmd+Q all ask about unsaved edits, then black out the rig. Quit from the Dock or logging out can't ask, so unsaved edits go to `.unsaved` files next to the originals.

## 10. Known risks

| Risk | Plan |
|---|---|
| Spout to DX12 interop is the least proven part | Build it as a standalone spike before relying on it |
| Syphon and Spout crates are young and little used | Keep them behind `VideoSource`; fork or replace if needed |
| wgpu releases often break dependants | Pin to wgpu 30, which `egui-wgpu` 0.38 uses, although 31 is out. Upgrade together |
| Sender and app on different GPUs (Windows laptops) | Detect it, show a clear warning, offer the CPU path |
| macOS App Nap throttling a background window | Hold an activity assertion while output is live |
| macOS local network permission silently blocking output | Surface send failures and explain the permission in the UI |
| Syphon discovery relies on a running macOS event loop | Keep one alive even in headless mode |

## 11. Build order

1. **Sampler.** Test pattern -> mips -> compute -> readback, no UI. *Done when* results match a brute-force CPU average within an agreed tolerance, across rotated, thin, tiny and huge pixels.
2. **First light.** Syphon in, one hard-coded fixture, Art-Net and sACN out. *Done when* a real fixture, or a packet viewer, follows Resolume.
3. **Patch core.** Profiles, placement, addresses, compiler, project files. *Done when* a multi-universe rig loads from a file and all addresses are covered by tests.
4. **Editor.** 2D view with video underlay, fixture sheet, arrangements, identify, undo. *Done when* a rig can be patched from scratch without touching a file. Built.
5. **Windows.** Spout GPU path. Run the interop spike alongside step 2, so surprises arrive early.
6. **Zones.** Multiple sources, crops, blending, filters and a zone editor.
7. **Later.** 3D view, MVR import, OSC/MIDI control, non-planar projections, DMX input and merging.

## 12. Deliberately excluded for now

- Built-in effects and media playback: Resolume and similar already feed us
- Moving-head control: this is a pixel mapper, not a lighting console
- A plugin system: profiles, project files and later OSC cover most tinkering
- Browser support: no Syphon, Spout or UDP there
