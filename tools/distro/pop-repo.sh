#!/bin/sh
# Turns Ubuntu 24.04 into what the packages see on Pop!_OS 24.04: Pop's
# release repository above Ubuntu's, and everything moved to Pop's versions.
# Runs as root; pop.Dockerfile and vm.sh both use it.
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends ca-certificates curl gnupg
curl -fsSL 'https://keyserver.ubuntu.com/pks/lookup?op=get&search=0x63C46DF0140D738961429F4E204DD8AEC33A7AFF' |
    gpg --dearmor --yes -o /usr/share/keyrings/pop-os.gpg
# This name and this format: pop-default-settings edits the file when it is
# installed and fails without it.
cat > /etc/apt/sources.list.d/pop-os-release.sources <<'EOS'
X-Repolib-Name: Pop_OS Release Sources
Enabled: yes
Types: deb
URIs: http://apt.pop-os.org/release
Suites: noble
Components: main
Signed-By: /usr/share/keyrings/pop-os.gpg
EOS
printf 'Package: *\nPin: release o=pop-os-release\nPin-Priority: 1001\n' > /etc/apt/preferences.d/pop-os
apt-get update
apt-get -y --allow-downgrades dist-upgrade
