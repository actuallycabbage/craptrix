# Craptrix

Craptrix is a pixel mapper. It samples live video across a lighting rig and outputs DMX over Art-Net and sACN.

![Example stage view](docs/screenshots/show.png)

## Video

- Takes live video from Resolume and other software over Syphon or NDI
- Maps several sources onto separate zones of the stage

## Stage

- Positions fixtures in metres on a 2D stage
- Arranges groups in lines, grids and circles

![Arranging fixtures in the stage editor](docs/screenshots/stage.png)

## Fixture profiles

- Draws custom pixel layouts to scale
- Imports GDTF files with their pixel positions and modes
- Supports 8 and 16 bit colour with white, amber and UV emitters

![The pixels of a wash light in the profile editor](docs/screenshots/profile.png)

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
