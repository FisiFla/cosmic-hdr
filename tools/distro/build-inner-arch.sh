#!/bin/sh
# Inside the container (build.sh starts it): the Arch package, into /out.
# The four trees come from the checkout mounted at the path COSMIC_HDR_REPO
# names.
set -eu
pacman -Syu --noconfirm git
git config --system --add safe.directory '*'
# makepkg refuses to run as root
useradd -m build
echo 'build ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/build
install -d -o build /build/pkg
install -o build -m 644 /pkgbuild/PKGBUILD /pkgbuild/cosmic-hdr.install /build/pkg/
chown -R build /cargo
cd /build/pkg
sudo -u build --preserve-env=COSMIC_HDR_REPO,COSMIC_HDR_TOP,COSMIC_HDR_COMP,COSMIC_HDR_SMITHAY,COSMIC_HDR_SETTINGS \
    env CARGO_HOME=/cargo makepkg --syncdeps --noconfirm
cp /build/pkg/*.pkg.tar.zst /out/
pacman -Qip /out/*.pkg.tar.zst
