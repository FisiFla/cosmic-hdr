#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
# Run from a checkout assembled by fetch-sources.sh. Keep the hardware
# tests separate so an unavailable render node never counts as a pass.
set -eu
cd "$(dirname "$(readlink -f "$0")")/../.."

case ${1:-} in
    cpu)
        for part in comp smithay settings applet; do
            sh packaging/ci/test-hdr.sh "$part"
        done
        ;;
    # The parts of "cpu", which CI runs side by side.
    comp)
        python3 -B -m unittest discover -s tools/distro/tests -p 'test_*.py'
        cd cosmic-comp
        cargo test --locked --lib -p cosmic-comp -p cosmic-comp-config -p cosmic-comp-color
        cargo test --locked -p cosmic-hdr
        cargo test --locked -p cosmic-comp-color --test '*'
        ;;
    smithay)
        cd smithay
        cargo test --lib --no-default-features \
            --features backend_drm,backend_gbm,backend_egl,renderer_gl,wayland_frontend
        ;;
    # Separate calls keep each binary's own libcosmic feature set.
    settings)
        cd cosmic-settings
        cargo test --locked -p cosmic-settings
        ;;
    applet)
        cd cosmic-settings
        cargo test --locked -p cosmic-hdr-applet
        ;;
    mesa)
        cd cosmic-comp
        # Debian 13's llvmpipe (Mesa 25.0.7, LLVM 19) draws nothing with the
        # surface shader on Intel Xeon 8573C and 6975P-C: every readback is
        # zero. On the same machines softpipe and unoptimised llvmpipe are
        # right, and so are 128-bit vectors. The cache does not tell vector
        # widths apart, so it has to be off as well.
        LP_NATIVE_VECTOR_WIDTH=128 MESA_SHADER_CACHE_DISABLE=true \
            EGL_PLATFORM=surfaceless LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe \
            HDR_TESTS_SURFACELESS=1 cargo test --locked -p cosmic-comp-color \
            --test capture_shader --test output_shader --test surface_shader -- --include-ignored
        ;;
    gpu)
        cd cosmic-comp
        HDR_TESTS_REQUIRE_GPU=1 cargo test --locked -p cosmic-comp-color \
            --test capture_shader --test output_shader --test surface_shader --test yuv_import \
            -- --include-ignored --nocapture
        ;;
    *) echo "usage: $0 cpu|comp|smithay|settings|applet|mesa|gpu" >&2; exit 2 ;;
esac
