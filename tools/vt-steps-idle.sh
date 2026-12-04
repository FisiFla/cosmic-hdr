# Steps for vt-test.sh: let the compositor settle, record the state, stop.
# With HDR on this checks the clean exit; with VT_TEST_HDR=off it is the SDR
# baseline and shows that stale colour state of the previous master is reset.
sleep 6
snap "settled (HDR ${VT_TEST_HDR:-on} in config)"
