# Applications in the COSMIC (HDR) session

Log in with **COSMIC (HDR)**, turn HDR on for the display in Settings →
Displays (or with `cosmic-hdr on`), then start the program.

Every entry says how far it was checked:

- **Seen**: a person looked at the display.
- **Measured**: a capture of the screen was compared with reference values;
  nobody judged it by eye.
- **Not tried**: what the program's own project or its users say to do,
  never run here.

Reports of what works and what does not are welcome, above all for the
entries marked *not tried*.

## Browsers

| Browser | What to do | Checked |
|---|---|---|
| Google Chrome | Nothing. HDR video plays as HDR. | Seen: a 4K HDR video on YouTube (Chrome 158, NVIDIA, LG OLED). Measured: an HDR10 clip within one code value of mpv's output. |
| Chromium, Brave, Edge, Electron programs | Nothing should be needed: they share Chrome's engine. | Not tried. |
| Firefox | HDR video on Wayland is off by default. `about:config` has the switches `gfx.wayland.hdr` and, from Firefox 152, `gfx.color_management.hdr`. Mozilla's bug tracker still lists open problems with it. | Not tried. |

On YouTube, right-click the video → *Stats for nerds*: the line *Color*
reads `smpte2084 (PQ) / bt2020` when the HDR stream is playing.

## Video players

| Player | What to do | Checked |
|---|---|---|
| mpv | `mpv --vo=gpu-next FILE`, or `cosmic-hdr run mpv FILE`, which adds the option. Needs an mpv that knows the colour-management protocol (0.40 or newer): the 0.37 of Ubuntu 24.04 and Pop!_OS 24.04 does not, and shows HDR video as SDR. | Measured: 10-bit BT.2020 PQ clips, 40 of 40 colour patches right on the HDR display (mpv 0.42). Not yet seen: how bright the highlights look next to desktop white. |
| mpv, frames straight from the decoder | `mpv --vo=dmabuf-wayland --hwdec=vaapi FILE`. mpv hands over the decoder's frames with their matrix and range, and the compositor converts them. | Measured on an Intel GPU (BT.601, BT.709, BT.2020; limited and full range). **Did not work with NVIDIA**: its VA-API driver gave mpv no device. Not tried on AMD. |
| Players built on mpv (Celluloid, Haruna, …) | Set `vo=gpu-next` in the player's mpv options. | Not tried. |
| VLC, Kodi, GStreamer players | Unknown. | Not tried. |

`cosmic-hdr calibrate`, and the **Calibrate…** button in Settings →
Displays that runs it, show their pattern with mpv, so they need mpv
installed.

## Games

### `cosmic-hdr run`

`cosmic-hdr run PROGRAM [ARGUMENT...]` starts a program with what the
sections below say to set, so the lines do not have to be remembered:

| Launch options in Steam | What is started |
|---|---|
| `cosmic-hdr run %command%` | the game with `PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1 DXVK_HDR=1` |
| `cosmic-hdr run gamescope -f -- %command%` | `DXVK_HDR=1 gamescope --hdr-enabled -f -- ...` |

- A variable that is already set is left as it is, so
  `DXVK_HDR=0 cosmic-hdr run %command%` keeps `DXVK_HDR=0`.
- While no display is in HDR mode, and in any session other than
  COSMIC (HDR), the program is started as it is, with one line saying why.
  The launch options can stay when HDR is switched off.
- `cosmic-hdr run --print PROGRAM ...` prints what would be started and
  starts nothing.
- It does not set `SDL_VIDEODRIVER` and does not touch `ENABLE_HDR_WSI`.
- **Steam from Flatpak** cannot see `cosmic-hdr`, which is a program of the
  system outside Flatpak's sandbox: put the variables into the launch
  options there.

Checked: what it sets and adds, by its tests and by `--print`. **No game
has been started through it yet.**

### Steam, Proton

HDR needs Proton's Wayland driver. In Steam, right-click the game →
Properties → Launch options:

```
PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1 DXVK_HDR=1 %command%
```

or `cosmic-hdr run %command%`, which sets the same three.

Not every Proton build knows `PROTON_ENABLE_HDR` (proton-cachyos has
dropped it); `DXVK_HDR=1` is what it sets in those that do, so the line
above has both. Then switch HDR on in the game's own settings.

Checked: measured with a Windows Vulkan test program through proton-cachyos
11.0 on the HDR display (NVIDIA, 4K): HDR10 and scRGB swapchains came out
right. **No real game has been run yet**, and `DXVK_HDR` was not part of
that test.

### gamescope

A game in a gamescope window gets HDR when the window is on a display with
HDR on. That includes games that need X11. Launch options:

```
DXVK_HDR=1 gamescope -f --hdr-enabled -- %command%
```

(or `cosmic-hdr run gamescope -f -- %command%`) without
`PROTON_ENABLE_WAYLAND`. This is the line gamescope's users give;
they also say to leave `ENABLE_HDR_WSI` unset with gamescope. gamescope
takes the display's peak and SDR brightness from the compositor; started
from a terminal it prints them, and "HDR output enabled".

Checked: measured with the same test program inside
`gamescope --hdr-enabled` (HDR10 and scRGB, nine cases). Not tried: `-f`,
`DXVK_HDR`, a real game. Known: with the SDR brightness set at or above
the peak brightness, gamescope treats the display as SDR.

### Native Linux games

| Kind | What to do | Checked |
|---|---|---|
| Vulkan | Nothing. The driver offers HDR10 (PQ), HLG, scRGB, linear BT.2020 and Display P3 surfaces; `vulkaninfo` lists them. The game has to pick one, usually with an HDR switch in its settings. | Measured with a test program (sRGB, scRGB, PQ). No game or engine tried. |
| SDL 3 | SDL 3 can put out HDR on Wayland. The game must run on Wayland (`SDL_VIDEODRIVER=wayland` when it does not by itself). | Not tried. |
| OpenGL | Unknown; do not count on it. | Not tried. |
| X11 programs (through Xwayland) | No HDR: they are shown as SDR, with the right colours and brightness. Use gamescope for an X11 game. | Measured: colours identical with HDR on and off. |

## Is it really HDR?

- `cosmic-hdr` lists each display and says whether HDR is on, and why not
  when it is not.
- The display itself: most TVs and monitors show an HDR badge, or say so in
  their information panel, while they get an HDR signal. With HDR on they
  get one all the time, whatever is on screen: the badge says that the
  display is in HDR mode, not that the program in front is sending HDR.
- The program: YouTube's *Stats for nerds* and gamescope's terminal output
  (both above), or a game's HDR switch that can now be turned on.
- By eye: bright highlights in HDR content are clearly brighter than a
  white window beside them. In SDR content nothing is brighter than white.

When something looks wrong, `cosmic-hdr report` writes a file for a bug
report; the README says what is in it.
