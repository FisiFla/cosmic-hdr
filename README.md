# COSMIC HDR

Native HDR for the [COSMIC](https://system76.com/cosmic) desktop: a build of
its compositor that drives a display as HDR10, installed as a second login
entry beside stock COSMIC.

- The normal desktop looks like it does in SDR, at a brightness you choose.
- HDR video and games reach the display as HDR (mpv, Chrome, native Vulkan
  games, Proton with its Wayland driver), through the Wayland colour
  management protocol.
- An HDR switch, three sliders and the display's color profile per display
  in Settings → Displays, and the same from a terminal with `cosmic-hdr`.
- An applet for the panel with the HDR switch and the desktop's brightness.
- Stock COSMIC is not touched. Pick **COSMIC (HDR)** at the login screen to
  use it and **COSMIC** to go back; both use the same settings and files.

This is an independent fork. The packaged release is based on COSMIC 1.12.0.
The [development branches](docs/DEVELOPMENT.md#the-four-trees) include newer
upstream changes and the fixes marked below. The published v1.12.0+hdr1
packages predate these fixes.

## What it needs

- Stock COSMIC 1.12.0 or later, installed from your distribution. The HDR
  build replaces two programs of it (the compositor and the settings app)
  inside its own session and takes everything else from the stock install.
- A display that announces HDR in its EDID — HDR10 (PQ), or HLG — on a port
  where the graphics driver offers the two connector properties `Colorspace`
  and `HDR_OUTPUT_METADATA`. `cosmic-hdr` says which of the two is missing.
  A display that announces both is sent HDR10; HLG is for the ones that
  announce nothing else, and nobody has looked at such a display yet.

| Graphics | Status |
|---|---|
| NVIDIA (RTX 3090, driver 620.73, HDMI 2.1 to an LG C2, 4K 120 Hz) | used daily by the author |
| AMD (RX 9070 XT, Mesa 26.3.3, kernel 7.4, HDMI to an LG TV, 4K 60 Hz) | HDR output works, checked by the author in a short session with the development branches; 120 Hz and VRR not checked |
| Intel | [YCbCr import tested](docs/APPS.md), HDR output to a display untested |

The compositor queries each driver's capabilities. Reports from Intel systems
and other AMD cards with an HDR display are especially useful.

## Install

To build the release from source, start with the tagged checkout below.
The source archive on GitHub omits the Git refs used to fetch the three
component trees.

```sh
git clone --branch v1.12.0+hdr1 https://github.com/FisiFla/cosmic-hdr.git
cd cosmic-hdr
```

The [latest release](https://github.com/FisiFla/cosmic-hdr/releases/latest)
has a package for each of these. Download the one for your distribution
and install it:

```sh
sudo pacman -U cosmic-hdr-1.12.0+hdr1-1-x86_64.pkg.tar.zst     # Arch, CachyOS
sudo apt install ./cosmic-hdr_1.12.0+hdr1_amd64.deb            # Pop!_OS 24.04
sudo dnf install ./cosmic-hdr-1.12.0+hdr1-1.fc45.x86_64.rpm    # Fedora 45
```

`SHA256SUMS` beside them has their checksums
(`sha256sum -c --ignore-missing SHA256SUMS`). The sections below say what
was tried on each distribution and how to build the package yourself.

All three packages install the same files: `cosmic-hdr` and
`start-cosmic-hdr` and the panel applet in `/usr/bin`, the compositor and
the settings app in `/usr/lib/cosmic-hdr`, and the login entry. Building takes a while (two
large Rust programs) and downloads the Rust crates they use.

### Arch, CachyOS

Built and installed on the author's machine (CachyOS), where HDR is in daily
use. Also built in a clean Arch container and tried in an Arch virtual
machine that was given the author's graphics card: with Arch's own kernel
and NVIDIA driver, the HDR signal, the desktop and HDR video in mpv came out
as on the author's install.

To build the package yourself:

```sh
cd packaging/arch
makepkg -si
```

If you installed from source before (`tools/install.sh`), run
`tools/uninstall.sh` first: its `cosmic-hdr` command in `/usr/local/bin`
would be found before the package's.

### Pop!_OS, Ubuntu

Built in a container with Pop!_OS 24.04's packages and tried in a Pop!_OS
24.04 virtual machine: the package installs, "COSMIC (HDR)" and stock
"COSMIC" both start from the login screen, and removing it leaves nothing
behind. With the author's graphics card given to the virtual machine
(Pop!_OS's own kernel and NVIDIA driver), HDR switched on and the desktop
was shown correctly. HDR video was not tried there: the mpv of Pop!_OS
24.04 (0.37) is too old to hand over HDR.

Pop!_OS also updates COSMIC between releases: its compositor was 1.12.0
itself when the virtual machine was made and a newer commit after an
update in December 2026. The HDR session ran with both, but after such an
update it tells you once that it is out of step with COSMIC (see the table
under "When something does not work").

Building the package asks for the distribution's own Rust, 1.95 or later,
as COSMIC 1.12 itself does. Plain Ubuntu 24.04 has neither that nor COSMIC 1.12: build from
source there (below), or use Pop!_OS's packages.

```sh
sh packaging/make-source.sh 1.12.0+hdr1 ..
cd .. && tar -xf cosmic-hdr-1.12.0+hdr1.tar.gz && cd cosmic-hdr-1.12.0+hdr1
sudo apt build-dep .
dpkg-buildpackage -b -us -uc
sudo apt install ../cosmic-hdr_1.12.0+hdr1_*.deb
```

### Fedora

Built in a Fedora 45 container and tried in a Fedora 45 virtual machine: the
package installs, both login entries start, and removing it leaves nothing
behind. HDR itself was not tried on Fedora: that virtual machine had no
graphics card or HDR display.

To build the package yourself:

```sh
sh packaging/make-source.sh 1.12.0+hdr1 ~/rpmbuild/SOURCES
sudo dnf builddep packaging/rpm/cosmic-hdr.spec
rpmbuild -bb packaging/rpm/cosmic-hdr.spec
sudo dnf install ~/rpmbuild/RPMS/*/cosmic-hdr-1.12.0+hdr1-*.rpm
```

### From source, any distribution

Needs Rust 1.95 or later and the development files of libinput, libseat,
libudev, libsystemd, libxkbcommon, libgbm, EGL, pixman, libdisplay-info,
Wayland, fontconfig, xcb and dav1d.

```sh
sh packaging/fetch-sources.sh 1.12.0+hdr1
(cd cosmic-comp && cargo build --release -p cosmic-comp -p cosmic-hdr)
(cd cosmic-settings && cargo build --release -p cosmic-settings)
(cd cosmic-settings && cargo build --release -p cosmic-hdr-applet)   # the panel applet; can be left out
tools/install.sh        # into /opt/cosmic-hdr; tools/uninstall.sh removes it
```

### Removing it

Remove the package (`pacman -R cosmic-hdr`, `apt remove cosmic-hdr`,
`dnf remove cosmic-hdr`) or run `tools/uninstall.sh`. The settings stay in
`~/.config/cosmic/com.system76.CosmicComp/v1/hdr_outputs`; stock COSMIC
ignores that file.

## Using it

1. Log out and pick **COSMIC (HDR)** at the login screen.
2. Settings → Displays → the display's tab → **HDR**. The display should
   say that it switched to HDR.

![Settings → Displays with the HDR switch on and its three sliders](docs/img/settings-displays.png)

The switch is only there for a display that announces HDR itself, on a port
where the driver offers it; the page says so when the driver does not.
With HDR on there are three sliders:

- **SDR brightness** — how bright the normal desktop is, in nits of white.
- **Peak brightness** — the brightest level sent to the panel. It starts as
  *automatic*: what the display gives for itself, or 800 nits when it gives
  nothing (many TVs give nothing; 1000 for a display driven with HLG). It
  only shows on HDR content with highlights above it; the desktop does not
  change. Once moved, an **Automatic** button puts it back. **Calibrate…**
  finds the panel's peak by eye; it is `cosmic-hdr calibrate`, described
  below, and is there while the display is showing HDR.
- **SDR color intensity** — 0 % shows normal content in its own colours;
  higher values stretch it towards the panel's full gamut. HDR content is
  not affected.

Everything applies at once and is remembered per display, not per port: a
display keeps its settings when it moves to another port. (Two displays of
the same model that give no serial number cannot be told apart, and are
remembered per port.)

### In the panel

The **HDR** applet has the HDR switch and the SDR brightness of every
display that can do HDR, and a button that opens the Displays page. Its
icon shows whether a display is in HDR mode. It is not put into the panel
for you: Settings → Desktop → Panel → Configure panel applets → Add applet.

![The HDR applet's popup above the panel: the switch and the SDR brightness of a display](docs/img/panel-applet.png)

### From a terminal

```
cosmic-hdr                      the settings, and what the compositor does with them
cosmic-hdr on [OUTPUT]          OUTPUT is a connector name such as HDMI-A-1;
cosmic-hdr off [OUTPUT]         it can be left out when there is no doubt
cosmic-hdr brightness 200
cosmic-hdr peak 800             or: cosmic-hdr peak auto
cosmic-hdr gamut 30
cosmic-hdr calibrate            find the panel's peak by eye
cosmic-hdr force on|off [OUTPUT]   override or restore HDR detection
cosmic-hdr profile FILE [OUTPUT]   an ICC profile for a display in SDR mode
cosmic-hdr profile none [OUTPUT]
cosmic-hdr run PROGRAM [ARGUMENT...]   start a game or a player set up for HDR
cosmic-hdr report [FILE]        write a report (default cosmic-hdr-report.txt)
cosmic-hdr help
```

On the development branches, if two GPUs both have a port called `DP-1`,
use the full name printed by `cosmic-hdr`, such as `card1-DP-1`. Profile
changes use the display ID from a running compositor. Outside the HDR
session they apply to the connector and leave saved display IDs alone.

`cosmic-hdr calibrate` shows a white square with a second square inside it.
Left and right change the inner square's level; go up until the inner
square can just no longer be told from the outer one, then press Enter. That
level is saved as the peak (q or Esc leaves it as it was). It needs mpv and
runs in the HDR session, on a display that is in HDR mode. It
only means something with the display's own tone mapping off (on LG TVs:
HDR game mode with HGiG) — otherwise the display compresses the highlights
itself and the squares differ at every level. It does not work for a
display driven with HLG (`cosmic-hdr` says "HLG" for it): there the peak
changes every level, not only the brightest; set it with
`cosmic-hdr peak N`. With the published package, run only one calibration
at a time and avoid editing the peak until it ends. The development CLI
locks the display during calibration and preserves a new peak set elsewhere.

`cosmic-hdr run` starts a program with what it needs to put out HDR: the
three variables below for a game through Proton, `--hdr-enabled` for
gamescope, `--vo=gpu-next` for mpv. While no display is in HDR mode, and in
any other session, it starts the program as it is, so it can stay in a
game's launch options. `cosmic-hdr run --print PROGRAM ...` shows what
would be started and starts nothing.

`cosmic-hdr force on` tells the compositor to believe you instead of the
display, for example behind an AV receiver that hides the display's EDID. It
cannot help where the driver does not offer HDR on the port.

`cosmic-hdr profile` takes the ICC profile of a display — the file a
colorimeter's software writes, or the one the display's maker ships — and
has the compositor convert every frame for that display: to its primaries,
through its tone curves, through its calibration. Programs that ask are told
the display's primaries. The profile is used while the display is in SDR
mode; in HDR mode the display is sent HDR10 and a profile says nothing about
what it does with that. The file is copied to
`~/.local/share/cosmic-hdr/profiles/`, so the original can go; after
measuring again, give the command the new file. Only matrix profiles are
taken (three primaries and three curves, the usual kind): `cosmic-hdr` says
why when a file is not used. Settings → Displays has the same as a row,
**Color profile**, with *Choose…* and *Remove*; it runs this command and
shows what the compositor does with the profile.

### HDR content

- **Video:** `cosmic-hdr run mpv file`, which is `mpv --vo=gpu-next file`.
  Chrome plays HDR video as HDR.
  A player that hands over the decoder's frames as they are
  (`mpv --vo=dmabuf-wayland --hwdec=vaapi`) says which matrix and range they
  are in, and the compositor converts them with those; that path was
  checked with an Intel GPU and did not work with NVIDIA's VA-API driver.
- **Native Vulkan programs** are offered HDR10 and scRGB surfaces by the
  driver. This was checked with a test program, not yet with a game.
- **Proton:** HDR needs Proton's Wayland driver. In Steam, set the launch
  options `cosmic-hdr run %command%`, or what it stands for:
  `PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1 DXVK_HDR=1 %command%`.
- **gamescope:** a game in a gamescope window gets HDR when the window is
  on a display with HDR on, and that includes games that need X11. The
  usual launch options in Steam are
  `DXVK_HDR=1 gamescope -f --hdr-enabled -- %command%` (without
  `PROTON_ENABLE_WAYLAND`), or `cosmic-hdr run gamescope -f -- %command%`.
  gamescope takes the display's peak and SDR brightness from the
  compositor.
- **X11 programs** (everything that runs through Xwayland, so most games
  without the options above) are shown as SDR, correctly.

[docs/APPS.md](docs/APPS.md) goes through browsers, video players and games
one by one, and says for each how far it was checked. No real game has been
run yet.

## When something does not work

Start with `cosmic-hdr`: for each display it says whether HDR is on, and if
not, why not.

| What you see | What to look at |
|---|---|
| No **COSMIC (HDR)** at the login screen | The package is not installed, or the login screen needs a restart (reboot). |
| The session starts but nothing about HDR is there | `start-cosmic-hdr --check` and `journalctl -t start-cosmic-hdr -b`. When your distribution changed how COSMIC starts, the HDR entry starts stock COSMIC rather than nothing, and says so there. |
| No HDR switch for a display | `cosmic-hdr`: either the driver offers no HDR on that port, or the display does not announce it (`cosmic-hdr force on`). |
| The switch is on, the display stays in SDR | `cosmic-hdr` says "refused" when the driver turned the signal down; send a report. Some cables and ports cannot carry 4K 120 Hz with 10 bits. |
| HDR video looks dim or flat | Set the peak: `cosmic-hdr calibrate`, or `cosmic-hdr peak N` with your panel's peak. |
| The mouse pointer looks wrong on an HDR display | In 1.12.0+hdr1 it is too large and cut off at the bottom and right at every display scale but 100 %. That is fixed on the development branches and will be in the next release. Until then, or for anything else wrong with it, add `COSMIC_HDR_SOFTWARE_CURSOR=1` to `/etc/environment` and log in again. If the fault is a different one, please send a report. |
| The picture freezes for about 3 seconds when HDR is switched (NVIDIA) | The driver waits for an event of its own; stock COSMIC and Plasma run into the same wait on a mode change. |
| A notification says "COSMIC HDR is out of step with COSMIC", or the HDR session misbehaves after an update of COSMIC | Your distribution has moved to another COSMIC release than the one the HDR build was made from. The HDR session still starts and may work; when it does not, use the stock entry until a matching build of this fork is out. `start-cosmic-hdr --check` says whether the two match. The notification comes once per update, not at every login. |

### Sending a report

```sh
cosmic-hdr report
```

writes `cosmic-hdr-report.txt` with hardware and session diagnostics.
**Read the file before sharing it.** In v1.12.0+hdr1, paths, profile
descriptions, log messages and incomplete EDIDs can reveal identifiers.
The development CLI omits profile names and paths, limits journal entries
to known events and fields, and skips the hardware section if the installed
compositor lacks the updated redaction code. Display models can still
appear. You can attach a reviewed report to an
[issue](https://github.com/FisiFla/cosmic-hdr/issues).

It works from any session, stock COSMIC and other desktops included.

## Known limits

- Screenshots and screen recordings are SDR. The compositor compresses
  the brightness of the whole display to fit. Bright parts of the desktop
  can look darker, and the brightest highlights can round to the same white.
  The development compositor also applies this conversion to scRGB content
  without a declared peak. A recording changes brightness once when HDR content
  appears or goes. COSMIC's screenshot and screencast programs take 8-bit
  pictures only, and the capture protocol has no way yet to say what
  colours a picture is in.
- No direct scanout on an HDR display: every frame goes through the
  compositor's output conversion.
- Video frames handed over as YCbCr with a named matrix and range are
  composited on every display, never scanned out directly.
- NVIDIA: the driver converts YCbCr frames with the matrix it is told, but
  as limited range whatever the range. A full-range video (rare; most video
  is limited range) handed over that way loses a little at black and at
  white. Mesa on Intel does both; AMD was not tried.
- HDR10 (PQ), and HLG for a display without it. No Dolby Vision or HDR10+.
- ICC profiles: matrix profiles only, not ones built as lookup tables, and
  only for a display in SDR mode. A display with a profile gets no direct
  scanout, and its mouse pointer is drawn with the picture instead of on the
  cursor plane. Programs cannot hand over pictures with an ICC profile of
  their own; they name primaries and a transfer function.
- The mouse pointer's soft shadow is mixed with the picture a little darker
  on an HDR display than on an SDR one.
- Switching to a text console from outside the session (`chvt`) leaves the
  display in HDR mode until the next program sets a mode. Logging out and
  crashes do not: a guard process switches HDR off then.
- `cosmic-hdr calibrate` raises the peak to its maximum while it shows its
  squares and puts it back when it ends, also when it is interrupted. Killed
  outright (`kill -9`) it cannot: `cosmic-hdr peak auto`, or the value you
  had, puts it right.
- NVIDIA: powering off one monitor while another stays on does not stick
  (stock COSMIC has the same problem with this driver).

## How it is built

Four source trees: this one (packaging, tools, documentation) and forks of
`cosmic-comp`, `smithay` and `cosmic-settings`. `docs/DEVELOPMENT.md` says
how they fit together and how changes are tested.

A release is named after the COSMIC release it is built on plus `+hdrN`,
for example `1.12.0+hdr1`.

## About this code

It was written with AI assistance (Claude), directed and tested by the
maintainer on the one machine in the table above. COSMIC's contribution
rules do not accept AI-generated code, so none of this is offered upstream;
it stays a fork that is rebased onto COSMIC releases.

Licence: GPL-3.0-only, as COSMIC's compositor (the smithay fork: MIT).
