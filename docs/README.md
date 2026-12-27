# Craptrix user guide

[Quick start](../README.md) · [Video sources](#video-sources) · [Editor](#editor) · [Patch](#patch) · [Nodes](#nodes) · [Troubleshooting](#troubleshooting) · [Profiles](#profiles) · [Project files](#project-files) · [Tests](#tests)

Run the commands below from the repository root. Craptrix has only been tested on macOS.

## Test Syphon and DMX output locally

Run each command in a separate terminal. The sender supplies test video, and the monitor draws the rig from the DMX packets it receives.

```sh
cargo run --release -- monitor examples/demo/project.toml
cargo run --release -p craptrix-source --example syphon_sender
cargo run --release -- edit examples/demo/project.toml
```

Use `run` in place of `edit` to run without a window. Both reload the project when you save changes in a text editor. Restart `monitor` after moving or repatching fixtures because it reads the project only at startup.

### Command-line options

- `edit PROJECT --offline` starts without sending anything. A project that doesn't exist yet is created when you save.
- `check PROJECT` finds mistakes and lists every fixture's address (`--csv` for a spreadsheet).
- `run PROJECT --pattern` works without Syphon, and `--to 127.0.0.1` sends every universe to `monitor` instead of the project's nodes. If those have numbers of their own, start `monitor` with `--ignore-nodes`.
- `list` shows the Syphon and NDI senders it can see.

## Video sources

```toml
[sources.main]
type = "syphon"          # From the same Mac. Add name = "Arena" to pick one sender.

[sources.camera]
type = "ndi"             # From the network. Takes the first sender it finds, unless...
name = "STUDIO (Arena)"  # ...named. Either half will do: "Arena" or "STUDIO".

[sources.test]
type = "pattern"
look = "discs"           # Orange and yellow discs, instead of the usual rainbow.
```

For video from the same Mac, Syphon is quicker and lighter. NDI needs its free runtime from [ndi.video](https://ndi.video) ([direct download for macOS](http://ndi.link/NDIRedistV6Apple)), which Craptrix looks for when a project first uses it. If it is somewhere unusual, set `NDI_RUNTIME_DIR_V6` to its folder. 1080p is plenty for most rigs, and much less work than 4K for both computers and the network.

NDI® is a registered trademark of Vizrt NDI AB.

## Editor

Edits take effect immediately. Saving writes them to disk and preserves comments and formatting.

New projects start with a test pattern. The name is optional. Choose a file on first save. The window title shows the project name or filename and indicates unsaved changes. Use **Rename Project** to change the name.

**Open** and **Open Recent** turn off the previous rig before loading the next project in the same window. **Save As** copies profiles to the new folder unless it contains different profiles with the same names.

### Workspaces

| Workspace | What you can do |
|---|---|
| **Patch** (Cmd+1) | Assign addresses and route universes to nodes. |
| **Stage** (Cmd+2) | Add, move, resize, copy and group fixtures. New fixtures get an ID and address automatically. Zones stay locked. |
| **Video** (Cmd+3) | Choose sources, crop and blend video, and position zones. Fixtures stay locked. |
| **Show** (Cmd+4) | Preview the rig, control brightness, blackout and output, and check sources and nodes. |
| **Profiles** (Cmd+5) | Define each fixture’s channels and pixel layout. |

Fixtures you select stay selected from one workspace to the next. A new project opens in Stage, and others where you left them.

Click the error and warning count in the top bar, then select an issue to jump to it. Yellow warnings include missing video, unresponsive nodes during output, **Identify** being on and **Send to nodes** being off.

### Shortcuts

| Do this | To |
|---|---|
| Click, Shift-click, drag across | Select fixtures |
| Shift-click, in the list on the left | Select everything from the last one to there. Cmd-click adds or removes one |
| Double-click, on the stage | Select the group a fixture is in |
| Double-click, in a list on the left | Rename it. Right-click for the same menu as on the stage |
| The underlined letter, in an open menu | Pick that item |
| Drag, arrow keys | Move the selection. Hold Cmd while dragging to turn snapping off, or on |
| Option-drag | Leave the original and move a copy |
| Drag a white square | Resize. Sticks to the edges of the picture. Option keeps the middle in place, and Shift the shape too |
| Drag from just outside a corner | Rotate, around the orange dot |
| Right-click a fixture, in any view | A menu with most of this. On an empty part of the stage, it can also add an empty group |
| Scroll, or drag with the right button | Pan |
| Pinch, Cmd-scroll, + and - | Zoom. The view zooms along when you resize the window |
| F, Shift+F | Show everything, or only the selection |
| I | Flash the selection, here and in the room |
| B, in Show | Blackout. Everything is still sent, but dark |
| Cmd+G, Shift+Cmd+G | Group, ungroup |
| Cmd+C, Cmd+X, Cmd+V | Copy, cut, and paste at the pointer |
| Cmd+S, Cmd+Z, Shift+Cmd+Z, Cmd+D, Cmd+A, Delete, Esc | As usual |

Number fields do sums: type `20/2`, `60+5` or `(3+1)*0.5` and press Enter. Or drag them.

The orange circle is 0, 0, where everything is measured from. The red line goes right from there, and the blue one up.

### Adding fixtures on the stage

Press **Add fixtures**, at the top, or A. Type any part of a name to find a profile; those already in the project come first. The up and down keys go along the list, and Enter picks one. If it isn't there, **New profile** starts one with six RGB pixels in a line, and opens it in Profiles. Each click on the stage then adds one, with the next ID and the next free address. Drag to add a row, which is a group that you can still change afterwards. The up and down keys change how many are in it, and R turns them a quarter. Press Esc when you are done.

### Sizes and copies

- **One fixture:** resizing changes how large that one is, whatever its profile says. Its pixels stretch along, so it samples what it covers. **Reset size** goes back to the profile.
- **The lock** next to Size keeps the proportions, there and when you pull on a corner. Zones and the pixels of a profile have one too.
- **Several, or a group:** resizing spreads them out or brings them together. The fixtures stay as large as they are. To change those, set their Size on the right.
- **Copies** get names, IDs and addresses of their own. If a whole group is selected, the copy is a group too. One fixture copied out of an arranged group comes loose, but Cmd+D puts it on the end of the group.
- What you copy is text from the project file, so you can paste it in another project, if that has the same profiles.
- **Deleting a group** deletes what is in it. Use Ungroup to keep that.

### Groups

A group moves what is in it together. It can also arrange it, in a line, a grid or a circle: each fixture then takes the next spot. Select a fixture and use Arrange to make one, or pick an arrangement for a group you have.

- **Adjust one:** drag it. It keeps that distance from its spot, whatever you do to the arrangement.
- **Bring one in:** set its Group. It goes on the end; set its Spot to put it somewhere else, and the others make room.
- **Swap one:** change its Profile. Its place, name and address stay.
- **Put a group in another:** set what it is Inside.
- **Take one out:** set its Group to (none), and its spot stays empty until you press Close gaps. Delete closes the gap, and "Delete, leave gap" doesn't.
- **Freeze** stops arranging and leaves everything where it is.

Grouping fixtures that are in a group already makes a group inside that one.

Changing groups never changes an address.

**Position sheet** pulls up every fixture as a row, to change the groups, spots, positions, rotations and sizes of many at once.

### Patch

Patch has three views, picked at the top left: the fixture sheet, universes, and nodes. The fixture sheet has every fixture as a row, much like grandMA3's patch. Click a heading to sort, type to filter. Click, Shift-click or Cmd-click rows to select them, and use the up and down keys to go along them. A change to one selected row goes for all of them.

**Add fixtures** (A) opens the same popup as in Stage. Here it also asks how many, and for the first ID and address, and they all go in at once. It suggests a free address. Every fixture has an ID. If you type one that is taken, the two swap.

An address is a universe and a channel, such as `3.101` (`3/101` works too). To change it, type a new one. With several selected, they go one after another from there in the order shown, so sort first if that matters. None are cut by the end of a universe, unless they are too big for one. Clear it to unpatch.

With fixtures selected, these are on the right:

- **Next free address** puts the selection wherever it fits.
- **Next free universe** puts it on universes that nothing else uses.
- **Flip** mirrors fixtures, horizontally or vertically, before any rotation. For a bar whose data goes in at the other end, flip it horizontally. Every other suits strips wired back and forth.

### Universes

A grid for every universe, 32 channels to a row, with live levels. Drag a fixture to patch it somewhere else, on any universe.

- Everything selected moves along. Drag across empty channels to select several, or click a universe's heading for all that is on it.
- Nothing changes until you let go, and Esc calls it off. Fixtures aren't cut by the end of a universe.
- Fixtures without an address are listed at the bottom left, under Not patched. Drag them in to patch them, or drop others there to unpatch them.
- Arrow keys move the selection a channel or a row at a time.

Beside the grids is a list with a line for each universe, for when there are many. You can drag there too, and between the two. Channels are narrow there, so fixtures snap to their neighbours unless you hold Cmd. Click a number to bring up its grid, or double-click a channel to patch the selection there.

Click a universe, in either, to see at the top right which nodes get it, on which port, and which number it goes out as. **Send to** adds a port for it to a node, and clicking a node's name takes you there. The list and the headings have this in short: `left 4` is port 4 of the node called left, and `no node` means that the universe has fixtures on it but isn't sent anywhere.

Addresses that clash are red, and the last working version keeps running until you fix them. Fixtures without an address stay in the rig, but are dark.

Universes count from 1 and are Craptrix's own list, shared by the whole rig, so an address always means one place. Nothing here depends on how or where it is sent.

### Nodes

The third view in Patch: where the universes go, over Art-Net or sACN. Your nodes are on the left, what the open one gets is in the middle, and its settings are on the right. Add these whenever you like, as the patch works without them. A new node gets every universe and reaches everything on the network. Its address decides how:

| Address | Art-Net | sACN |
|---|---|---|
| Empty | Broadcast to every node on the network | Multicast to every node that wants the universe |
| An IP address | Only to that node | Only to that node |

Empty also reaches other software on this computer. Give Art-Net nodes their addresses if you have more than a few universes, since every device on the network has to deal with a broadcast.

While Nodes or Show is open, or you are sending to an Art-Net node with an address, Craptrix asks which Art-Net nodes are on the network. Those you don't have yet are below your own. **Add** takes over a node's address and the universes it is set to. Nodes that you have get a green dot if they were found, and a yellow one if not.

`monitor` responds to Art-Net discovery, so you can test it without hardware. See [Troubleshooting](#troubleshooting) if a node is missing.

Click a node to see what it gets. Turn off **Every universe** there to give a node ports of its own, as many as you like. For each, choose which universe it gets and which number that goes out as. So two nodes that both count from 0 can stay that way, if each has its address. Several ports can get the same universe, and one with nothing on it is sent dark.

- **Add port** adds one for the next universe up, and **Add missing** one for everything patched that the node doesn't get yet.
- Several universes can go out as the same number. They are merged, with the highest level winning on each channel, and an orange warning points it out. The same goes for two nodes with the same address.
- Click a port's number to select it, with Shift or Cmd for several. Drag it to move it, and right-click it to add one next to it, duplicate it or delete it. Delete, Cmd+D and Cmd+A work too.
- **Count up** numbers the selected ports on from the first of them.
- A grey number goes with the universe. One that you change is fixed, and stays when another universe goes on that port. **Auto** lets go of it again. Nodes that were found on the network start out fixed, since their ports are set on the node.

- **On:** turning it off blacks the node out and keeps its settings.
- **Network:** shows up if this computer is on several. Automatic sends to all of them, or picks the one that leads to the address.
- **Offset** (above the universes): added to the numbers universes go out as, and can be negative. Without it, universe 1 is Art-Net 0, as Art-Net counts from 0, or sACN 1. Ports with a fixed number keep it.
- **Priority** (sACN): if a node hears several sources, the highest wins. 100 is usual.

The frame rate is the same for all of them, so it is in Show. Restart Craptrix after changing it.

In the file, everything but the name is optional:

```toml
[[nodes]]
name = "stage left"
protocol = "sacn"       # or "artnet", the default
address = "10.0.0.5"
interface = "en0"
enabled = false
priority = 120          # sACN only
offset = 100            # universe 1 goes out as sACN 101
ports = [1, 2, { universe = 9, sent_as = 3 }]
```

### Profiles

A profile describes one kind of fixture: its channels, and where its pixels are. Use Add in Profiles to start one, or Edit next to a fixture's profile in Patch to change the one it uses. **Add to rig** takes you to Patch to number and address some. Fixtures that use it follow along as you edit.

- **Channels** lists every channel in order, to compare with the fixture's manual. The pixels follow the video. Give any others, such as a dimmer or strobe, a name and the value to hold them at. Click a channel's number to add one next to it, or to move or delete it.
- In the picture, the data goes from the green pixel to the red one, along the arrows.
- Line, Matrix and Ring cover most fixtures. For anything else, pick the closest one, switch the layout to Points, and drag each pixel into place. Each point can have its own size and rotation.
- **Import** reads a GDTF file, which many manufacturers publish for their fixtures at [gdtf-share.com](https://gdtf-share.com). You can also drop one on the window. Pick the modes you want, compare the size and pixel order with the manual, and check the values that the other channels are held at. How accurate it is depends on who made the file.
- Besides red, green and blue there are white, warm white, amber, lime and cyan. Each takes over what it can from the others, so the mix still matches the picture. For warm and cool white fixtures, use Warm white and White.
- UV follows how violet the picture is, since video has none. To hold it at a fixed level instead, leave it out and add its channel after the pixels, if it comes last.
- Each profile is a file in `profiles/`, shared by every project in the same folder. Deleting or renaming one leaves the old file as `NAME.toml.removed` once you save.

`depth` is only in the file.

## Project files

The [festival project](../examples/festival/project.toml) has 132 fixtures on 65 universes and its own test pattern.

The [annotated demo](../examples/demo/project.toml) covers most settings. See [project.rs](../crates/craptrix-core/src/project.rs) and [layout.rs](../crates/craptrix-core/src/layout.rs) for the full definitions.

| Section | Answers |
|---|---|
| `[sources.NAME]` | Where does the video come from? |
| `[[zones]]` | Where is the picture in space? |
| `[[groups]]`, `[[fixtures]]` | What is in the rig, where, and at which address? |
| `[[nodes]]` | Where are the universes sent? |
| `profiles/*.toml` | What is each kind of fixture? |

A fixture in the file:

```toml
[[fixtures]]
name = "bar 1"
profile = "bar-60-rgbw"
id = 101                # from 1, and assigned if you leave it out
address = "3.101"       # in quotes, or 3.1 and 3.10 would be the same
flip_horizontal = true  # mirrored left to right, so a bar's data goes in at the far end
flip_vertical = true    # mirrored top to bottom
split_pixels = true     # let a pixel start in one universe and end in the next
size = [1.2, 0.05]      # metres wide and high, if not what the profile says
```

## Troubleshooting

### A node is missing

Discovery only works with Art-Net. Add sACN nodes manually. For Art-Net:

1. Check that the node and Mac are on the same subnet. Many nodes default to `2.x.x.x` or `10.x.x.x`.
2. In **System Settings → Privacy & Security → Local Network**, allow Craptrix or the terminal you launched it from.
3. Check **Patch → Nodes** for a warning that another application is using the Art-Net port. This can prevent discovery replies from reaching Craptrix.

### The monitor shows the old layout

Restart `monitor` after moving fixtures or changing addresses. It reads the project once at startup.

### Recovering unsaved edits

After a crash, reopen the project to restore unsaved edits. Craptrix keeps them in a `.unsaved` file beside the project until you save. If you hadn’t saved the project yet, Craptrix offers to restore it on launch.

## Tests

```sh
cargo test --workspace
```

Rust 1.95 or later is needed; `rust-toolchain.toml` picks 1.100. The tests need a GPU, and a logged-in desktop session for Syphon. Set `CRAPTRIX_SCREENSHOTS` to a directory to get pictures from the editor's tests.

To time each frame at another video size, run these in two terminals:

```sh
cargo run --release -p craptrix-source --example syphon_sender 3840 2160 "Bench"
cargo run --release -p craptrix-source --example bench examples/demo/project.toml "Bench"
```

For an NDI sender, give its name to `bench` and add `ndi` after it.
