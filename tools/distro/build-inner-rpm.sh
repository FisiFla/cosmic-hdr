#!/bin/sh
# Inside the container (build.sh starts it): the .rpm from the source archive
# in /src, into /out.
set -eu
dnf install -y rpm-build 'dnf-command(builddep)'
tar -xf "/src/cosmic-hdr-$VERSION.tar.gz" -C /build "cosmic-hdr-$VERSION/packaging/rpm/cosmic-hdr.spec"
spec="/build/cosmic-hdr-$VERSION/packaging/rpm/cosmic-hdr.spec"
dnf builddep -y "$spec"
rustc --version; cargo --version
mkdir -p "$HOME/rpmbuild/SOURCES"
cp "/src/cosmic-hdr-$VERSION.tar.gz" "$HOME/rpmbuild/SOURCES/"
rpmbuild -bb "$spec"
cp "$HOME"/rpmbuild/RPMS/*/*.rpm /out/
rpm -qip /out/cosmic-hdr-*.rpm
rpm -qlp /out/cosmic-hdr-*.rpm
rpm -qRp /out/cosmic-hdr-*.rpm
