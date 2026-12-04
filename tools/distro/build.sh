#!/bin/bash
# usage: build.sh <pop|fedora|arch> ...
#
# Builds the package for a distribution in a clean container of it, from the
# commits packaging/ci/commits.sh names (HEAD here, the fork branches as
# pushed): what .github/workflows/packages.yml does on GitHub, on this
# machine. Needs docker. The package and the whole log land in
#   work/distro/<name>/        (<name>.log, *.deb / *.rpm / *.pkg.tar.zst)
# Cargo's downloads are kept in work/distro/cache between runs; nothing else
# is.
#
#   pop      Ubuntu 24.04 with System76's repository (pop.Dockerfile); Rust
#            from that repository
#   fedora   fedora:latest, Rust from Fedora
#   arch     archlinux:base-devel
#
# DISTRO_IMAGE_<NAME>=image takes another image (DISTRO_IMAGE_FEDORA=fedora:44).
set -u
HERE="$(dirname "$(readlink -f "$0")")"
ROOT="$(dirname "$(dirname "$HERE")")"
W="$ROOT/work/distro"
eval "$(sh "$ROOT/packaging/ci/commits.sh" | sed 's/^/export /')" || exit 1
mkdir -p "$W/src" "$W/cache/cargo"
rc=0
for name in "$@"; do
    out="$W/$name"; rm -rf "$out"; mkdir -p "$out"
    var="DISTRO_IMAGE_${name^^}"
    common=(--rm -e "VERSION=$COSMIC_HDR_VERSION" -e CARGO_HOME=/cargo
        -v "$W/cache/cargo:/cargo" -v "$out:/out" -v /build)
    case $name in
        pop)
            image="${!var:-cosmic-hdr-pop:24.04}"
            [ -n "${!var:-}" ] || docker build -q -t "$image" -f "$HERE/pop.Dockerfile" "$HERE" > /dev/null || exit 1
            inner=build-inner-deb.sh ;;
        fedora) image="${!var:-fedora:latest}"; inner=build-inner-rpm.sh ;;
        arch) image="${!var:-archlinux:base-devel}"; inner=build-inner-arch.sh ;;
        *) echo "build.sh: no such distribution: $name"; exit 1 ;;
    esac
    case $name in
        arch)
            common+=(-v "$ROOT:$ROOT:ro" -v "$ROOT/packaging/arch:/pkgbuild:ro"
                -e COSMIC_HDR_REPO -e COSMIC_HDR_TOP -e COSMIC_HDR_COMP
                -e COSMIC_HDR_SMITHAY -e COSMIC_HDR_SETTINGS) ;;
        *)
            sh "$ROOT/packaging/make-source.sh" "$COSMIC_HDR_VERSION" "$W/src" \
                "$COSMIC_HDR_TOP" "$COSMIC_HDR_COMP" "$COSMIC_HDR_SMITHAY" "$COSMIC_HDR_SETTINGS" > /dev/null || exit 1
            common+=(-v "$W/src:/src:ro") ;;
    esac
    {
        echo "== $name: image $image, top $COSMIC_HDR_TOP comp $COSMIC_HDR_COMP smithay $COSMIC_HDR_SMITHAY settings $COSMIC_HDR_SETTINGS"
        docker run "${common[@]}" -v "$HERE/$inner:/inner.sh:ro" "$image" \
            sh -c "sh /inner.sh; rc=\$?; chown -R $(id -u):$(id -g) /out /cargo; exit \$rc"
        echo "== $name: exit $?"
    } > "$out/$name.log" 2>&1
    tail -n 1 "$out/$name.log"
    grep -q "== $name: exit 0" "$out/$name.log" || rc=1
done
exit $rc
