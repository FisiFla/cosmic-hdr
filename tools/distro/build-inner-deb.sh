#!/bin/sh
# Inside the container (build.sh starts it): the .deb from the source archive
# in /src, into /out.
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends build-essential devscripts equivs
tar -xf "/src/cosmic-hdr-$VERSION.tar.gz" -C /build
cd "/build/cosmic-hdr-$VERSION"
# the build dependencies as debian/control names them, from the distribution
mk-build-deps -i -r -t 'apt-get -y --no-install-recommends' debian/control
rustc --version; cargo --version
dpkg-buildpackage -b -us -uc
cp /build/*.deb /out/
dpkg-deb -I /out/cosmic-hdr_*.deb
dpkg-deb -c /out/cosmic-hdr_*.deb
