# Craptrix

Craptrix is a pixel mapper written in Rust. It samples live video across a lighting rig and outputs DMX over Art-Net and sACN.

![A festival rig in Craptrix with a rainbow running across all of its fixtures](docs/screenshots/show.png)

## Video

- Takes live video from Resolume and other software over Syphon or NDI
- Maps several sources onto separate zones of the stage
- Averages the video over the real area of each pixel on the GPU so that thin battens and rotated fixtures don't flicker

## Fixtures

- Positions fixtures in metres on a 2D stage
- Arranges groups in lines, grids and circles that stay editable
- Imports GDTF files with their pixel positions and modes
- Has a profile editor for custom pixel layouts and channel orders
- Supports 8 and 16 bit colour with white, amber and UV emitters

![Arranging fixtures in the stage editor](docs/screenshots/stage.png)

## Patch and output

- Patches in a fixture sheet or by dragging on a DMX grid
- Finds Art-Net nodes on the network
- Remaps universes per node so you can swap one without repatching

![Fixtures laid out on DMX universes](docs/screenshots/universes.png)

## Try it

Install [Rust](https://rustup.rs) and run:

```sh
cargo run --release -- edit examples/festival/project.toml --offline
```

[User guide](docs/README.md) · [Architecture](ARCHITECTURE.md)
