# Corner Lamp — Eddies

Native Rust desktop lamp for the HYTE portrait display. Rust drives the convection and wgpu renders the scene (Direct3D 12 on Windows, Metal on macOS). No browser, WebView or Desktop Ambient installation is needed. From this repository's root, use Rust 1.95+ and build from the lockfile:

```powershell
cargo build --locked --release
.\target\release\corner-lamp.exe
# Optional: start with the feed on, borderless on display 2
.\target\release\corner-lamp.exe --feed --fullscreen --display 2
```

On Windows, `corner-lamp.exe` is a GUI application: opening it in Explorer does not create a console. Command-line flags still work. For diagnostic text and a synchronous exit code from PowerShell, run with redirected standard handles:

```powershell
$lamp = Start-Process .\target\release\corner-lamp.exe -ArgumentList '--help' -RedirectStandardOutput .\lamp-out.txt -RedirectStandardError .\lamp-error.txt -Wait -PassThru
Get-Content .\lamp-out.txt, .\lamp-error.txt
$lamp.ExitCode
```

On Windows, right-click **Corner Lamp** in the notification area (check the hidden-icons overflow if needed) and choose **Preferences…**. This opens a separate desktop window without selecting the lamp on the HYTE screen. It prefers a regular desktop monitor over a narrow portrait display or the active fullscreen lamp display. **Done** and the title-bar **×** close only Preferences; choose **Preferences…** again to reopen it or bring the existing window forward. Both surfaces edit the same settings. The lamp window must still be running; if you explicitly minimize the lamp before opening Preferences, restore the lamp window first.

With Corner Lamp focused, press `Ctrl+,` on Windows or `Cmd+,` on macOS to toggle the inline controls. There is no button over the lamp. Choose a display while windowed and use **Save selected display for full screen** to launch there next time. **Start windowed instead** clears the saved display. If the saved display is unavailable, the lamp opens in a window. `--windowed` and `--fullscreen [--display N]` override placement for one launch; the numbered list in controls uses the same order as `--display N`. `F11` toggles full screen; `Esc` closes controls and leaves full screen. The palette, follow mode, intensity, glow and motion save automatically. Display placement and the Desktop Ambient feed retain their existing settings.

The viewport is the tank, with no drawn bottle or cap. The base and crown hold wax between bursts. In the portrait target, resizing changes travel room without stretching the bulbs; very small logical windows reduce the shapes isotropically so they remain readable. Display scaling changes raster density, not logical geometry.

Most resting wax sits beyond the viewport, leaving a narrow rim at each end. Apart from those rims, visible wax belongs to a moving parcel, its neck, or a small detached droplet. On return, a bulb stretches toward the receiving rim before it drains. The rim compresses and rebounds as the returning wax flows into it.

Stronger pinches, returns, and mid-tank contacts can shed a small wax droplet. Droplets carry wax from the impact, arc through the liquid, and return it to a rim. Gentle contacts do not shed droplets.

At departure, a rounded head draws away against a trailing neck. The neck continues directly from the source pool's contour. A larger pair starts with a wider bridge, and the largest heads can spend more time drawing wax toward mid-tank without speeding up. The neck carries the extension; the head stays round and gives up wax late in the pull. When the waist breaks, the source half retracts into the rim. The returning head-side wax enlarges the moving head and gives it a short outward kick and a damped wobble. Draws vary in size, reach and speed, and a smaller lobe can follow once the first neck clears. A strong split can also leave a small bead moving back toward the rim while its larger head moves away.

The window targets 30 FPS. Sustained late redraws or unfinished artwork submissions first lower the internal render resolution, then step down to 20 or 15 FPS if necessary. It keeps the last completed artwork instead of queueing catch-up draws, and raises quality one step at a time after a sustained on-time period. The lamp does not detect games or change process priority. Fullscreen placement and the lighting feed's scene aspect stay fixed during a quality change.

The Rust motion model circulates a conserved wax budget between two reservoirs. Some draws are stickier than others: they feed a longer, slower lobe and keep its neck visible longer, taking more wax when the reservoir has room. Lower-adhesion drops sever sooner. Large bodies ease into a slow drift; smaller drops can kick away from the neck and settle into a cruise. Either end can shed a second, smaller parcel once its leading one clears the mouth. The reservoirs also skip some secondary launches, leaving more wax for a larger lobe. Rising and falling parcels squash and recoil against each other, then return their wax on arrival. It is a reduced-order model, not a full two-fluid simulation. The GPU draws the resulting shapes as one continuous field. Color changes gradually with height, not with a shaded plane across each form.

**Glow** controls a colored halo along the actual contours and a softer spread into the liquid. It ranges from `0.00` (off) to `4.50`. With no saved appearance, Windows starts at `2.75` and macOS starts at `1.12`. Existing saved values are kept. Nearby emitters add their light outside the wax without changing its interior pigment. Pin glints, translucent pearls, broken glints, and occasional larger bubbles with lit arcs drift behind the wax at different speeds.

**Glow spread** controls how far the soft outer bloom reaches into the glass, including in Follow the sun. `1.00` keeps the tighter halo; `2.50` is the default; `3.00` is the widest. Both settings are remembered. Glow at `0.00` also turns off the outer bloom.

**Saturation** starts at `1.0` (original color). Try `1.5` on a display that looks washed out. It adjusts the finished color rather than the lamp intensity, works with manual palettes and Follow the sun, and is remembered. The optional Desktop Ambient feed follows the rendered color. To compare without changing preferences, add `--saturation 1.5` to a `--preview` command.

## Playback

**Running** renders the lamp normally. **Paused** holds exactly the last composited artwork, including its light and colors. Resizing fits that frame without stretching it; new appearance settings take effect when you run the lamp again. **Off** blacks only the lamp canvas; controls stay available. Neither idle mode advances the wax, samples the GPU feed, or schedules animation or solar redraws. Returning to Running starts from the held motion time without catching up; Follow the sun applies the current daylight palette. Pausing after the Off canvas is displayed holds black until Running.

Choose a mode in **Playback** in Preferences or the inline controls. Each launch starts Running. Playback does not change saved display, feed, or appearance preferences.

On Windows, a script in the same interactive logon session can control the running instance without focusing it:

```powershell
$exe = (Resolve-Path .\target\release\corner-lamp.exe).Path
$lamp = Start-Process $exe -ArgumentList '--playback','paused' -RedirectStandardOutput .\lamp-out.txt -RedirectStandardError .\lamp-error.txt -Wait -PassThru
Get-Content .\lamp-out.txt
$lamp.ExitCode
```

Pass exactly one of `running`, `paused`, `off`, or `status`. On success, stdout is one line containing the live mode in lowercase and the exit code is zero. A set command is acknowledged by the app's playback owner, not by the taskbar or the LED receiver. `status` reads that owner without changing the mode. An absent endpoint, rejection or timeout returns a nonzero exit and a diagnostic on stderr; after a timeout use `status` to reconcile before deciding whether to retry. On Windows, the first instance reserves its local playback pipe before opening a window; another launch in the same interactive logon fails without starting artwork or the feed. Call `--playback` with the same `corner-lamp.exe` path used by the running instance, not a copy in a build or staging directory. Before sending the command, the CLI checks the connected server’s kernel-reported process, exact Windows-reported executable path, user SID, logon SID, and Windows session. Failed verification sends no command. Live CLI control is Windows-only; macOS uses the inline controls.

The local transport is `\\.\pipe\CornerLamp.Playback.v1.<session>.<logon-sid>` (remote clients are rejected). Each connection carries one message byte: `01` Running, `02` Paused, `03` Off, or `10` Status (hex). The reply is the accepted mode byte (`01`–`03`) or `00` for rejection. The CLI is the supported scripting interface.

## Solar palettes

**Follow the sun** is an opt-in, standalone mode. It uses a city-level latitude and longitude to estimate sunrise and sunset on the device. There are no API requests, location permissions, or Aether dependencies. The lamp and its Desktop Ambient feed get the same palette.

Open **Edit daily looks** in Settings to customize Sunrise, Day, Sunset, and Night. Each look has three wax colors, a glass tint, and a brightness multiplier. **Reset this look** restores the selected look's original values in the editor. **Preview on lamp** pins the selected look while the lamp is running, without changing its saved mode or the Desktop Ambient feed. Use **Save looks** to keep edits; closing Settings discards unsaved changes and restores normal playback colors. Existing appearance files are read as before, and the app writes `appearance-v4.txt` only after an edit.

All four daily looks and their previews share the lamp's **Glow** and **Glow spread** settings. On Windows, the defaults are `2.75` and `2.50`; saved values are kept. Resetting an individual look does not reset these shared controls.

- **Sunrise:** orange wax below, sky-blue wax above, with rose-pink glass.
- **Day:** yellow-green and jade wax with dark mustard-yellow glass.
- **Sunset:** orange, magenta and violet wax with dark red-orange glass.
- **Night:** cyan wax below, deep blue wax above, with purple glass at a lower light level.

The sunrise and sunset palettes peak at the calculated events. Each eases in and out over 90 minutes on either side, shortened on unusually short days or nights. Hue blends take the short path around the color wheel so the wax stays saturated. The motion speed and saved display do not change. Calculations use UTC and a location-based solar date, not the computer's time zone. They are approximate and do not model local terrain or clouds.

Try it for one launch with `corner-lamp --solar-location 43.65,-79.38` (Toronto example). To use a location at sign-in too, save one `latitude,longitude` line in `%LOCALAPPDATA%\Corner Lamp\solar-location.txt` on Windows, or `~/Library/Application Support/Corner Lamp/solar-location.txt` on macOS, then relaunch. Latitude must be from −65 to +65; the current schedule assumes a daily rise and set. Longitude is −180 to +180, negative west of Greenwich. With no saved appearance, a valid location enables **Follow the sun** by default. After that, the selected mode and manual palette are remembered. With no valid location, the follow setting uses local fixed hours (07:00 and 19:00) instead of calculated solar times.

Review a specific solar moment without moving the simulation clock or changing the running app:

```sh
corner-lamp --preview sunrise.png --solar-location 43.65,-79.38 --solar-at 2026-06-21T05:36:00-04:00 --time 14
```

## Desktop Ambient feed

Off by default. **Publish lamp colors to Desktop Ambient** saves the opt-in for future launches; `--feed` enables it for one launch. Corner Lamp does not read the screen, change display settings or control LEDs. It downsamples only its own base scene before the control overlay, without cropping or letterboxing the tank. Frames are sent at most 10 times per second from an ephemeral IPv4 loopback socket to `127.0.0.1:47973`. There is no retransmit queue.

| Bytes | Meaning |
| --- | --- |
| 0–3 | ASCII `CLF2` |
| 4–11 | Unsigned Unix epoch milliseconds, little-endian, stamped at send |
| 12–19 | Width and height of the base scene as two little-endian 32-bit integers |
| 20–7699 | 64×40 RGB24, row-major, top row first, covering the full scene |

Desktop Ambient is a separate app. Select **Corner Lamp (app only)** there to use this feed. The receiver must support `CLF2` for aspect-aware preview; the lamp works independently with the feed turned off. Paused stops sending; Desktop Ambient holds its last LED frame and the preview waits after the existing 1.5-second freshness window. Entering Off (or enabling the feed while already Off) attempts one all-black `CLF2` frame without a GPU readback, within the existing send cadence. It does not keep sending, and UDP has no delivery acknowledgement. If Running is selected before the send slot, artwork can resume immediately, but the pending black packet takes priority over resumed color. If the socket does not accept the black packet, the app reports a feed error and stops sending instead of resuming color. Multiple Off transitions before that slot share the same pending dispatch; explicitly disabling the feed cancels it.

## Headless checks

```sh
cargo test --locked --all-targets
cargo run --locked --release -- --preview ./amber-detached.png --time 6 --preset amber
```

`--preview <new.png>` saves an overlay-free frame without a window or network. Optional `--size WIDTHxHEIGHT` gives a 1× canvas and defaults to `341x1280`; `--time` defaults to `3`; `--preset` accepts `amber`, `radio`, `jade`, `citron`, `dusk`. Direct seeks and incremental playback use the same seeded solver. The canvas resize checks test for live edge-to-edge coverage and track the same isolated rendered bodies at different logical sizes and raster densities. Headless playback checks do not measure fullscreen FPS.

The production-shader tests measure connected wax silhouettes without glow or the heater, compare open edges with the same region of a wider render, and verify the continuous contact between approaching forms. Neck fixtures check that the waist thins before separation, that both halves retract into their own masses, and that the halo does not streak past the tip. Other fixtures check exterior light, the absence of a wax-face band, overlapping halos, distinct air bubbles at the same size, and highlight stability between pixel centers.

`corner-lamp --feed-test <port>` renders the same shader at a fixed portrait aspect and sends 20 moving frames over about two seconds to an isolated localhost listener. Use a free test port, not the reserved live port `47973`. The test suite binds a spare port itself. Neither headless command needs a window, but both need a working Metal or DX12 adapter.
