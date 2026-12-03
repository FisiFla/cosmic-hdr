#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

// The frame of an HDR output for a capture. The texture is the HDR
// intermediate (gamma 2.2 with the sign kept, 1.0 = SDR white, as bright as
// peak_nits) and a capture ends at SDR white: what is brighter is rolled off
// into the range below it, as cosmic_comp_color::pipeline::capture_roll_off.
// luminance of SDR white in cd/m^2
uniform float sdr_nits;
// brightest luminance of the frame in cd/m^2
uniform float peak_nits;

// SMPTE ST 2084 (PQ), as in clipped_surface.frag.
const float CS_PQ_M1 = 0.1593017578125;
const float CS_PQ_M2 = 78.84375;
const float CS_PQ_C1 = 0.8359375;
const float CS_PQ_C2 = 18.8515625;
const float CS_PQ_C3 = 18.6875;

// PQ EOTF, code value 0..1 -> 0..1 (1.0 = 10000 nits).
float cs_pq_eotf(float x) {
    float e = clamp(x, 0.0, 1.0);
    float p = pow(e, 1.0 / CS_PQ_M2);
    float num = max(p - CS_PQ_C1, 0.0);
    float den = CS_PQ_C2 - CS_PQ_C3 * p;
    return pow(num / den, 1.0 / CS_PQ_M1);
}

// PQ inverse EOTF, nits -> code value 0..1.
float cs_pq_inv(float nits) {
    float y = clamp(nits, 0.0, 10000.0) / 10000.0;
    float ym = pow(y, CS_PQ_M1);
    return pow((CS_PQ_C1 + CS_PQ_C2 * ym) / (1.0 + CS_PQ_C3 * ym), CS_PQ_M2);
}

// BT.2390 roll-off from peak_nits to sdr_nits, as tonemap_bt2390.
vec3 roll_off(vec3 color) {
    if (peak_nits <= sdr_nits) {
        return color;
    }
    vec3 nits = sign(color) * pow(abs(color), vec3(2.2)) * sdr_nits;
    float m = max(nits.r, max(nits.g, nits.b));
    if (m <= 1e-6) {
        return color;
    }
    float sp = cs_pq_inv(peak_nits);
    float e1 = min(cs_pq_inv(m) / sp, 1.0);
    float max_lum = cs_pq_inv(sdr_nits) / sp;
    float ks = 1.5 * max_lum - 0.5;
    if (e1 < ks) {
        // below the knee: the value as it is, not one that went through two
        // powers and came back a hair off
        return color;
    }
    float t = (e1 - ks) / (1.0 - ks);
    float t2 = t * t;
    float t3 = t2 * t;
    float e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
             + (t3 - 2.0 * t2 + t) * (1.0 - ks)
             + (-2.0 * t3 + 3.0 * t2) * max_lum;
    vec3 rel = nits * (cs_pq_eotf(e2 * sp) * 10000.0 / m) / sdr_nits;
    return sign(rel) * pow(abs(rel), vec3(1.0 / 2.2));
}

void main() {
    vec4 color = texture2D(tex, v_coords);

#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0) * alpha;
#else
    color = color * alpha;
#endif

    // un-multiply
    if (color.a > 0.0) {
        color.rgb /= color.a;
    }

    color.rgb = roll_off(color.rgb);

    // re-multiply
    color.rgb *= color.a;

    gl_FragColor = color;
}
