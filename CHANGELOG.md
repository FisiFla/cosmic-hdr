# Changelog

Versions are named `<COSMIC release>+hdr<N>`: the COSMIC release this build is based on, then `+hdr` and a counter for this fork's own releases.
For example, `1.12.0+hdr1` is the first build of this fork on COSMIC 1.12.0.

## 1.12.0+hdr2 — 29 December 2026

Update if you use Arch or CachyOS: 1.12.0+hdr1 cannot run there any more since the distribution moved to libdisplay-info 0.4, and its login entry starts stock COSMIC instead.

Thanks to TheAssFoundation, who found and fixed several of these.

### Fixed

- The mouse pointer on an HDR display was too large and cut off at the bottom and right, at every display scale but 100 %.
- A program could crash the compositor with a shared-memory buffer that is resized to nothing or cannot be read.
- A mouse pointer theme you picked could be replaced by another one that it inherits from, such as Breeze.
- The HDR panel applet no longer crashes at logout.
- Two programs changing the display settings at the same time (Settings, the applet, `cosmic-hdr`) no longer undo each other's change.
- `cosmic-hdr calibrate` locks the display while it runs, restores the peak after a failure, and keeps a new peak that was set elsewhere meanwhile.
- A color profile is only assigned to the display it was picked for, also when the displays change in between.
- Changing color settings no longer sends frames to a sleeping display. They apply when it wakes.
- Two graphics cards that both have a port called `DP-1`, for example, are told apart: `cosmic-hdr` prints the full name, such as `card1-DP-1`.
- Video buffers that change their color matrix or range without new pixels are shown with the new one.
- Screenshots and recordings of scRGB content without a declared peak keep more of the highlights.
- Reports (`cosmic-hdr report`) leave out profile names, paths and free text from the log.
- The notice that COSMIC HDR is "out of step" compares with COSMIC 1.12.0, the release this build is for.

### Changed

- The compositor and the settings app include what COSMIC's developers added after 1.12.0, up to 10 December 2026: among others several crash fixes, a cursor theme setting with a preview, and a permission for X11 programs that emulate input. The rest of the desktop stays the one of your distribution.
- Works with libdisplay-info 0.4.
- Updated dependencies, including those with known security problems.

### What was tried

- On an AMD RX 9070 XT, before packaging: HDR on and off at 4K 60 Hz, and the mouse pointer at five display scales. That build was the same compositor code.
- Each package is installed in a virtual machine of its distribution, where COSMIC (HDR) and stock COSMIC must both start from the login screen.
- Not tried on real hardware: this release on NVIDIA, 120 Hz and VRR on AMD, and color profiles, sleep and wake, and reconnecting a display with the changes above.

The known limits are in the README.

## 1.12.0+hdr1 — 4 December 2026

### Display

- HDR output for a display that announces HDR10 (PQ) in its EDID, or HLG when it announces nothing else, on a port where the graphics driver offers the `Colorspace` and `HDR_OUTPUT_METADATA` properties.
- An HDR switch per display, and three sliders while HDR is on: SDR brightness, peak brightness, and SDR colour intensity.
- Peak brightness starts as automatic: what the display gives, or 800 nits when it gives nothing (1000 for a display driven with HLG). An **Automatic** button puts it back.
- Settings are kept per display, so a display keeps them when it moves to another port.
- Colour profiles (ICC, matrix profiles only) for a display in SDR mode.
- An environment variable, `COSMIC_HDR_SOFTWARE_CURSOR=1`, for a mouse pointer that looks wrong on an HDR display.
- Screenshots and screen recordings of a display with HDR content on it keep the detail in the highlights: the picture is rolled off into the SDR range, not cut off at white.

### Applications

- HDR video in Chrome, and in mpv with `--vo=gpu-next`.
- Native Vulkan games get HDR10 and scRGB surfaces from the driver.
- Proton games with Proton's Wayland driver (`PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1`).
- gamescope windows get HDR when they are on a display with HDR on.
- Video handed over as YCbCr, with its matrix and range named, is converted with those (for example mpv with `--vo=dmabuf-wayland --hwdec=vaapi`).
- X11 programs (through Xwayland) are shown as SDR.

### Settings and command line

- Settings → Displays: the HDR switch, the three sliders, and a **Color profile** row with *Choose…* and *Remove*.
- Settings → Displays: a **Calibrate…** button beside the peak brightness, which runs `cosmic-hdr calibrate` for that display after saying what it shows and which keys it takes.
- A panel applet, **HDR**, with the HDR switch and the SDR brightness of each display that can do HDR. It is added by hand, in Settings → Desktop → Panel.
- `cosmic-hdr` shows the state of each display, and sets it with `on`, `off`, `brightness`, `peak`, `gamut`, `calibrate`, `force`, `profile` and `report`.
- `cosmic-hdr run PROGRAM` starts a game or a player set up for HDR: Proton's three variables for a game, `--hdr-enabled` for gamescope, `--vo=gpu-next` for mpv. In Steam's launch options: `cosmic-hdr run %command%`. Without a display in HDR mode it starts the program as it is.
- `cosmic-hdr report` writes `cosmic-hdr-report.txt`, a file for bug reports.
- A **COSMIC (HDR)** login entry beside stock **COSMIC**. Both use the same settings and files.

### Packaging

- Packages for Arch, Pop!_OS and Fedora. They install `cosmic-hdr`, `start-cosmic-hdr` and `cosmic-hdr-applet` in `/usr/bin`, and the compositor and settings app in `/usr/lib/cosmic-hdr`.
- A build from source for any distribution, with `tools/install.sh` into `/opt/cosmic-hdr`.
- Stock COSMIC is not changed. Removing the package leaves the settings file in place, and stock COSMIC ignores it.
- At login, a check that the distribution's COSMIC is still the release this build was made from. When it is not, the HDR session still starts, and one notification says that it may misbehave until this fork catches up.
- Man pages for `cosmic-hdr` and `start-cosmic-hdr`, and completions for bash, zsh and fish.

### Known limits

- Screenshots and screen recordings are SDR. While something HDR is on a display, a capture of that display is squeezed into the SDR range as a whole: highlights keep their detail, and the bright parts of everything else come out a little darker than they would without it (white as a light grey). A recording changes brightness once when HDR content appears or goes. COSMIC's screenshot and screencast programs take 8-bit pictures only, and the capture protocol has no way yet to say what colours a picture is in.
- No direct scanout on an HDR display: every frame goes through the compositor's output conversion.
- Video frames handed over as YCbCr with a named matrix and range are composited on every display, never scanned out directly.
- NVIDIA: the driver converts YCbCr frames with the matrix it is told, but as limited range whatever the range. A full-range video (rare; most video is limited range) handed over that way loses a little at black and at white. Mesa on Intel does both; AMD was not tried.
- HDR10 (PQ), and HLG for a display without it. No Dolby Vision or HDR10+.
- ICC profiles: matrix profiles only, not ones built as lookup tables, and only for a display in SDR mode. A display with a profile gets no direct scanout, and its mouse pointer is drawn with the picture instead of on the cursor plane. Programs cannot hand over pictures with an ICC profile of their own; they name primaries and a transfer function.
- The mouse pointer's soft shadow is mixed with the picture a little darker on an HDR display than on an SDR one.
- Switching to a text console from outside the session (`chvt`) leaves the display in HDR mode until the next program sets a mode. Logging out and crashes do not: a guard process switches HDR off then.
- `cosmic-hdr calibrate` raises the peak to its maximum while it shows its squares and puts it back when it ends, also when it is interrupted. Killed outright (`kill -9`) it cannot: `cosmic-hdr peak auto`, or the value you had, puts it right.
- NVIDIA: powering off one monitor while another stays on does not stick (stock COSMIC has the same problem with this driver).
