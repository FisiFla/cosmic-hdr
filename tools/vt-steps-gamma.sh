# Steps for vt-test.sh: a gamma table another DRM master left on the CRTC.
#
# kms-hdr (the tool the stock session runs at login) loads an sRGB-to-PQ table
# into GAMMA_LUT. A compositor that sends PQ itself has to clear it whenever
# it takes the displays over, at start and after every switch back. The
# `luts=` field of each snap line shows what is set.
#
# Leaves the live session without kms-hdr's state; run it again afterwards.
KMS_HDR=/usr/local/bin/kms-hdr
sleep 6
snap "compositor started"

sudo chvt "$HOME_VT"
sleep 3
sudo timeout 30 "$KMS_HDR" > /dev/null 2>&1
sleep 3
snap "live session on VT $(sudo fgconsole), kms-hdr applied"

sudo chvt "$VT"
sleep 6
snap "switched back, compositor resumed"
