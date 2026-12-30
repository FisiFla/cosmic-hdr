# Working on COSMIC HDR

## The four trees

| Tree | Based on | What it holds |
|---|---|---|
| this one | — | packaging, tools, documentation |
| `cosmic-comp/` | `pop-os/cosmic-comp` `master@5035d8a` | the HDR work, and the `cosmic-hdr` command (`cosmic-comp/cosmic-hdr/`) |
| `smithay/` | `Smithay/smithay` `840be4e` | colour state in atomic commits; matrix and range hints for the import of YCbCr dmabufs |
| `cosmic-settings/` | `pop-os/cosmic-settings` `master@8ae4259` | the HDR controls on the Displays page |

Keep all three component directories together. The compositor uses the
sibling Smithay checkout and the cryoglyph patch in
`../cosmic-settings/third-party/`. Settings also carries a cosmic-mime-apps
patch. See `cosmic-settings/third-party/README.md` for the upstream commits,
licenses and when to remove the patches. Update both workspace lockfiles
when changing the shared patch. The three branches are `comp/hdr`,
`smithay/hdr` and `settings/hdr` in the
[public repository](https://github.com/FisiFla/cosmic-hdr).

New code lives in files of its own wherever it can, with small hooks in the
upstream files, so that a rebase onto the next COSMIC release stays cheap.

## Building

From a fresh checkout, fetch the three development branches before building.
For a release, follow the [tagged build instructions](../README.md#from-source-any-distribution).

```sh
git fetch origin '+refs/heads/*/hdr:refs/remotes/origin/*/hdr'
sh packaging/fetch-sources.sh origin/comp/hdr origin/smithay/hdr origin/settings/hdr
(cd cosmic-comp && cargo build --release -p cosmic-comp -p cosmic-hdr)
(cd cosmic-settings && cargo build --release -p cosmic-settings)
(cd cosmic-settings && cargo build --release -p cosmic-hdr-applet)
tools/install.sh
```

The applet (`cosmic-settings/cosmic-hdr-applet`) is a crate of the settings
workspace and is built by a cargo call of its own: built together with
`cosmic-settings`, both would get the union of the libcosmic features the
two ask for. It compiles the Displays page's `hdr.rs` into itself
(`#[path]`), so what it reads and saves is what the page reads and saves.

The release profile uses fat LTO, which is slow;
`CARGO_PROFILE_RELEASE_LTO=thin` is enough while iterating. The compositor
embeds its commit id at build time (`build.rs`), and cargo does not re-run
that for a commit alone: `touch cosmic-comp/build.rs` before the build whose
commit id matters.

## Tests

Run these from the top of the assembled source tree. The first two work
without a display. For the Mesa tests install EGL and llvmpipe (on Debian,
`libegl1-mesa-dev` and `libgl1-mesa-dri`). The full build environment is
listed in [the integration workflow](../.github/workflows/integration.yml).

```sh
sh packaging/ci/test-hdr.sh cpu   # tools, compositor, colour, config, CLI, Smithay, Settings and applet
sh packaging/ci/test-hdr.sh mesa  # surfaceless shader comparisons on llvmpipe
sh packaging/ci/test-hdr.sh gpu   # real render nodes and NV12 import, requires hardware
```

CI runs the parts of `cpu` side by side. Each also works alone: `comp` (tools,
compositor, colour, config and CLI), `smithay`, `settings` and `applet`.

Plain `cargo test` lists the hardware and EGL cases as ignored. The last two
commands explicitly include the required cases and fail when their backend
is missing. Numerical comparisons use nearest sampling to isolate the
shader. A separate round-trip check exercises linear filtering.
`HDR_TESTS_VERBOSE=1` prints the readback. The GPU run also checks the
matrix and range of a YCbCr buffer. Drivers known to ignore the range are
listed in `tests/yuv_import.rs` under `RANGE_HINT_IGNORED`. The test fails
when one of them starts applying the hint so the list can be updated.

Pushes and pull requests for each of the four branches run the CPU and Mesa
checks. A component change is tested with the other development branches.
The packages workflow passes the tested commits to each package builder.
A tag build resolves the matching set of four release tags.

`tests/icc_profiles.rs` holds the ICC reader against LittleCMS.
`tests/data/icc/make.py` writes the test profiles and, with `--reference`,
the colours `transicc` gives for them (`reference.txt`; needs lcms2's
tools). Profiles that Ghostscript installs are checked as well when they are
the files the reference was made from (`reference-system.txt` has their
checksums), and skipped with a line otherwise. The ICC stage of the output
shader is a program of its own and is read back on every render node
(`icc_encode_matches_reference_on_every_gpu` in `tests/output_shader.rs`):
it indexes an array of uniforms by a value, which a GLSL ES 1.00 driver may
refuse.

With real clients, in a compositor window on your desktop (a few seconds per
run): `tools/e2e-mpv.sh` shows a test pattern with mpv as SDR and as
PQ / BT.2020 and compares captures; `tools/e2e-yuv.sh` plays it as H.264
through VA-API in four YCbCr encodings (`wp_color_representation_v1`) and
compares each capture with the pattern. Both need `tools/shot` built
(`cargo build` in it). The second needs the nested compositor on the GPU
that decodes; its header says how.

On real displays, without touching the session you are sitting in:
`tools/vt-test.sh <compositor binary> [steps script]` starts the compositor
in a login session of its own on a spare VT, with private config and state
under `work/vt/`, runs a `tools/vt-steps-*.sh` script against it and
switches back. It takes over the displays for the length of the run, needs
passwordless sudo, and refuses to run while the display under test is in
standby. `tools/kms-state.py` reads back what the kernel is sending to each
connector; that, and frame captures, are what the steps scripts compare.
`tools/vt-steps-dpms.sh` checks kernel power state before, during and
after HDR and ICC changes. Set `VT_TEST_DRIVER` for the debugfs driver
(default `nvidia-drm`). Set `VT_OTHER_OUTPUT` to also change the other
display while the test output sleeps.
`tools/vt-steps-capture.sh` is the one for captures themselves: grey bars
up to 1000 cd/m² (`tools/capture-bars.py`) must come out rolled off into
the SDR range, and an SDR pattern before and after them as it is. Steps
that compare a capture taken while HDR content was on the display with one
taken without put the second through that roll-off first
(`tools/patches.py ... --rolled`).

The scripts were written on one machine and default to its connectors:
the display under test is `HDMI-A-1` (`VT_TEST_OUTPUT`, and the argument of
`tools/sink-awake.py`), the second display `DP-3` (`VT_OTHER_OUTPUT`;
`OUTPUT2` in `vt-steps-p1.sh`). Set these for another machine.
`vt-steps-settings.sh` and `vt-steps-gamma.sh` have that machine's names in
them and are of no use elsewhere as they are.

Nothing in software can see the panel. What was only ever checked by
reading state back is listed in the ledger, not here.

`COSMIC_HDR_SIGNAL=hlg` (or `pq`) in the compositor's environment sends
every HDR output that signal, whatever the displays announce: the way to
try HLG on a display that takes both. Without it a display gets HLG only
when its EDID has HLG and not PQ.

## Installed files

`packaging/install-files.sh` is the one list. The packages call it with
`DESTDIR`; `tools/install.sh` calls it for `/opt/cosmic-hdr`. It refuses a
compositor binary that is not the HDR build (it looks for the heading of
`cosmic-comp --hdr-report` in the file, the same check `cosmic-hdr report`
makes before it runs a compositor binary). With `APPLET` set it installs
the panel applet too: the binary, its entry in `applications/` (the panel
finds applets by `X-CosmicApplet=true` there, and knows this one by the
file's name, which is the applet's `APP_ID`) and its icon. The man pages
(`packaging/man/`) and the completions for bash, zsh and fish
(`packaging/completions/`) are written by hand: a new command or option of
`cosmic-hdr` is added there too.

`start-cosmic-hdr` does not carry a copy of the distribution's
`start-cosmic`: at every login it derives its script from the installed one
and falls back to stock COSMIC, with a line in the journal, when that file no
longer looks as expected.

It also compares the distribution's COSMIC with the release this build is
for: `install-files.sh` writes that release and its cosmic-comp commit
(from `packaging/stock-release`) into the script, with the upstream commit
the forks are built on (from `packaging/upstream`, it can be a newer one).
Stock COSMIC is in step when it is either. The script asks the stock
compositor for its commit (`cosmic-comp --version`; the Arch, Fedora and
Pop!_OS builds of 1.12.0 all name the tag's commit). When they differ, the
session starts with the HDR compositor all the same, the journal says so,
and the user gets one desktop notification per pair of releases
(`start-cosmic-hdr --notify`, sent with `notify-send` or else `busctl`;
what was told is kept in `~/.local/state/cosmic-hdr/out-of-step`).
`start-cosmic-hdr --check` prints the comparison.

## Releases

A version is `<COSMIC release>+hdr<N>`. It is written in four places:
`packaging/arch/PKGBUILD`, `packaging/rpm/cosmic-hdr.spec`,
`debian/changelog` and `cosmic-comp/cosmic-hdr/Cargo.toml`.

```sh
packaging/tag-release.sh 1.12.0+hdr2       # checks the four, tags the four trees, pushes the tags
                                           # (not with a separate public copy: see Publishing)
packaging/make-source.sh 1.12.0+hdr2 OUT   # the source archive for the deb and rpm builds
```

The Arch package builds from the tags. To build something untagged, name
the commits (`COSMIC_HDR_TOP`, `COSMIC_HDR_COMP`, `COSMIC_HDR_SMITHAY`,
`COSMIC_HDR_SETTINGS`, and `COSMIC_HDR_REPO` for another copy of the
repository); `make-source.sh` takes four commits the same way.

The packages require stock COSMIC at the base release or later, with no
upper bound: an update of stock COSMIC must never be held back by this
package. The price is that the HDR session can misbehave after such an
update until the fork is rebased; the stock login entry is always there.

`.github/workflows/packages.yml` builds the three packages in clean
containers (Arch, Ubuntu 24.04 with Pop!_OS's repository, Fedora), when it
is started by hand or for a release tag. For a tag it then makes a
**draft** release with the three packages, a `SHA256SUMS` file and the
text `packaging/release-notes.sh` prints (the install commands and that
version's part of `CHANGELOG.md`), after
`.github/workflows/install-test.yml` has installed each package in a virtual
machine and logged into it. A draft is seen by nobody else: publish it with
`gh release edit v<version> --draft=false`. `tools/distro/build.sh` runs
the same builds on this machine.

`tools/distro/vm.sh` installs a package in a virtual machine of each
distribution, from its official cloud image, and logs into it: the login
entry must start a desktop with the HDR compositor, stock COSMIC must still
start beside it, and removing the package must leave nothing behind. A
virtual display has no HDR. For that, `tools/distro/gpu.sh` lends the VM the
host's graphics card (`sudo tools/distro/gpu.sh run tools/distro/vm.sh arch
gpu`): the guest then drives the real displays, and what it programs and
captures is checked as on the host (Arch and Pop!_OS guests so far, NVIDIA
only). Enable the IOMMU, save your work and log out first. Run
`tools/distro/gpu.sh check` over SSH to check the selected card (`GPU`,
default `0000:01:00.0`). The helper stops the configured display manager
and refuses to detach a busy card. Its recovery timer stops only the test
scope and returns the card to the host. A failed restore leaves the state
in `/run/cosmic-hdr-gpu` for `sudo tools/distro/gpu.sh restore` to retry.
Read the header of `gpu.sh` before the first run.

A package built with a machine's own compiler flags (`-march=native`,
`target-cpu=native`) only runs on that kind of machine. Packages for other
people come from a clean build environment.

## The upstream bases

`packaging/upstream` names, for each fork, the upstream repository and the
commit the fork is built on. A rebase onto a new COSMIC release changes
that file together with the version and `packaging/stock-release`.

`packaging/try-rebase.sh` says whether the forks still apply to a newer
upstream — the newest release tag without an argument, or a tag or branch
you name (`master`) — and which files conflict if not. If a target is an
ancestor of the recorded base, the check reports that the base already
includes it. It merges in git's
object store only: no branch and no working tree changes. It does not
build anything, so "applies" means that the text fits, not that it
compiles. `.github/workflows/upstream.yml` runs it weekly.

`packaging/rebase.sh [REF]` merges the new upstream into the three forks
(smithay first, onto the commit upstream cosmic-comp pins) and writes the
new bases into `packaging/upstream`. Both scripts use the same check to
recognise a change confined to the smithay pin in cosmic-comp's Cargo files.
The merge keeps the local path and checks the resulting lockfile with Cargo.
At any other conflict it stops and names the files. Resolve the conflicts,
commit the merge and run it again. It merges and
never rewrites history, pushes nothing, and commits nothing in this tree.
After it: the version in its four places, `packaging/stock-release`, a build, the tests, and a look
at the session before a release.

## Publishing

Development happens in one repository that holds the four trees as
branches (`main`, `comp/hdr`, `smithay/hdr`, `settings/hdr`) with their
whole history. That history is not for publication: it has machine details
in it. What gets published is made by

```sh
packaging/make-public.sh OUTDIR https://host/owner/name 'Name <email>'
```

a new repository in `OUTDIR` with the same four branches and the four
release tags, where this tree is one commit and each fork is one commit on
top of its upstream commit. The address replaces the development
repository's in the packaging files; the author is never taken from the git
configuration. Before it writes anything the script searches every file
that would be published for the home directory, the login and host names,
the git identity and the serial numbers of the connected displays, and
checks that EDID test data has no serial number; a hit stops it. It pushes
nothing: publishing is creating the empty repository and two `git push`
commands, which the script prints.

After that the public repository has a history of its own, and later
changes are carried into the same `OUTDIR` (or a clone of the public
repository) by

```sh
packaging/update-public.sh OUTDIR 'What changed, for public readers'
packaging/update-public.sh --release OUTDIR 'COSMIC HDR 1.12.0+hdr2'
```

It runs `make-public.sh` (with its search) into a temporary directory and
puts each tree that changed on top of its public branch as one commit, so
nothing public is rewritten; a fork that was rebased gets its new upstream
commit as a second parent. `--release` also makes the four tags there, and
is then what a release is tagged with: `tag-release.sh` would tag the
development repository, whose packages carry the wrong address. The
script refuses when a public branch has commits it did not write (a
merged pull request must come into the development trees first) and
prints the `git push` commands instead of pushing. Pushing `v<version>`
starts the package builds, so it goes last.

`PROGRESS.md` and the plans are marked `export-ignore` in `.gitattributes`
and are in neither the published tree nor the source archive.
