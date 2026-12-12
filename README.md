# Corner Lamp

A digital lava lamp for Windows and macOS. Built for tall displays, with flowing wax, adjustable glow, and colors that can follow the sun.

<img src="docs/media/sunset-motion.webp?v=38de5cad" width="400" alt="Animated Sunset lamp: pink wax descends, merges into the lower pool, and sinks below the surface">

[Watch Sunset, Night, and Day side by side (10-second MP4)](docs/demo.mp4)

## Colorways

Captured from the macOS app at different points in the wax simulation.

| Sunset | Night | Day |
| :---: | :---: | :---: |
| <img src="docs/media/sunset.png" width="200" alt="Magenta wax drawn up from the gold lower pool"> | <img src="docs/media/night.png" width="200" alt="Blue wax stretching down from the top of the lamp"> | <img src="docs/media/day.png" width="200" alt="Two joined lime-green lobes floating above the lower pool"> |

## Run it

Build from source with Rust 1.95 or newer:

```sh
cargo run --locked --release
```

Open settings with `Ctrl+,` on Windows or `Cmd+,` on macOS. On Windows, you can also open **Preferences…** from the tray. Press `F11` to toggle fullscreen.

Choose a palette or turn on **Follow the sun** for sunrise, day, sunset, and night looks. Use **Running**, **Paused**, or **Off** to control playback. The optional **Desktop Ambient** feed shares the lamp’s colors with Desktop Ambient.
