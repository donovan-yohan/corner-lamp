# Corner Lamp

Corner Lamp turns a tall display into a lava lamp on Windows or macOS. Pick a palette, adjust the glow, or let the colors shift from sunrise to night.

<img src="docs/media/sunset-absorption.webp" width="400" alt="Animated Sunset lamp: pink wax descends, merges into the lower pool, and sinks below the surface">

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

Choose **Manual** to keep one palette or **Follow the sun** to cycle through sunrise, day, sunset, and night. Use **Running**, **Paused**, or **Off** to control playback.

## Match your PC lights to the lamp

On Windows, [Desktop Ambilight](https://github.com/donovan-yohan/desktop-ambilight) can send the lamp’s colors to OpenRGB without capturing the rest of your desktop.

1. In Corner Lamp settings, under **Desktop Ambient**, enable **Publish lamp colors**.
2. In Desktop Ambilight, select **Corner Lamp (app only)** as the source.
3. Check the preview, map your lights, and click **Start lights**.
