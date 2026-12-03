// Taken from niri and modified, licensed GPL-3.0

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

uniform vec2 geo_size;
uniform vec4 corner_radius;
uniform mat3 input_to_geo;
uniform float noise;

// Colour stage: converts the texel from the client's colour space into the
// compositor's (the frame's primaries, gamma 2.2 with the sign kept, 1.0 = SDR
// white). color_tf == 0.0 switches it off.
uniform float color_tf;       // 1 power, 2 piecewise sRGB, 3 linear, 4 PQ, 5 HLG
uniform float color_gamma;    // exponent for color_tf == 1
uniform float color_scale;    // TF output -> multiples of the content's reference white
uniform mat3 color_matrix;    // content primaries -> the frame's primaries
uniform float color_dst_sdr;  // nits of the output's SDR white
uniform float color_src_peak; // content peak in output nits
uniform float color_dst_peak; // output peak in nits
uniform float color_black;    // the content's black, in the unit color_scale produces

// SMPTE ST 2084 (PQ), as in offscreen.frag.
const float CS_PQ_M1 = 0.1593017578125;
const float CS_PQ_M2 = 78.84375;
const float CS_PQ_C1 = 0.8359375;
const float CS_PQ_C2 = 18.8515625;
const float CS_PQ_C3 = 18.6875;
// ARIB STD-B67 (HLG).
const float CS_HLG_A = 0.17883277;
const float CS_HLG_B = 0.28466892;      // 1 - 4 * A
const float CS_HLG_C = 0.559910729529562; // 0.5 - A * ln(4 * A)

// Piecewise sRGB EOTF for a >= 0.
float cs_srgb_eotf(float a) {
    if (a <= 0.04045) {
        return a / 12.92;
    }
    return pow((a + 0.055) / 1.055, 2.4);
}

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

// HLG inverse OETF, signal -> scene linear.
float cs_hlg_inv_oetf(float x) {
    if (x <= 0.5) {
        return x * x / 3.0;
    }
    return (exp((x - CS_HLG_C) / CS_HLG_A) + CS_HLG_B) / 12.0;
}

// Client-encoded texel -> compositor space. Mirrors
// cosmic_comp_color::pipeline::decode_surface.
vec3 color_decode(vec3 e) {
    vec3 lin;
    if (color_tf == 1.0) {
        lin = sign(e) * pow(abs(e), vec3(color_gamma));
    } else if (color_tf == 2.0) {
        lin = sign(e) * vec3(cs_srgb_eotf(abs(e.r)), cs_srgb_eotf(abs(e.g)), cs_srgb_eotf(abs(e.b)));
    } else if (color_tf == 3.0) {
        lin = e;
    } else if (color_tf == 4.0) {
        lin = vec3(cs_pq_eotf(e.r), cs_pq_eotf(e.g), cs_pq_eotf(e.b));
    } else {
        // HLG: inverse OETF per channel, then the OOTF (the 1000 nits factor is in color_scale).
        lin = vec3(cs_hlg_inv_oetf(e.r), cs_hlg_inv_oetf(e.g), cs_hlg_inv_oetf(e.b));
        float ys = dot(lin, vec3(0.2627, 0.6780, 0.0593));
        if (ys <= 0.0) {
            lin = vec3(0.0);
        } else {
            lin = lin * pow(ys, 0.2);
        }
    }

    vec3 nits = (lin * color_scale - color_black) * color_dst_sdr;

    // BT.2390 roll-off, as tonemap_bt2390. In the content's own primaries, so
    // that it does not depend on the frame's primaries.
    float m = max(nits.r, max(nits.g, nits.b));
    if (color_src_peak > color_dst_peak && m > 1e-6) {
        float sp = cs_pq_inv(color_src_peak);
        float e1 = min(cs_pq_inv(m) / sp, 1.0);
        float max_lum = cs_pq_inv(color_dst_peak) / sp;
        float ks = 1.5 * max_lum - 0.5;
        if (e1 >= ks) {
            float t = (e1 - ks) / (1.0 - ks);
            float t2 = t * t;
            float t3 = t2 * t;
            float e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
                     + (t3 - 2.0 * t2 + t) * (1.0 - ks)
                     + (-2.0 * t3 + 3.0 * t2) * max_lum;
            nits *= cs_pq_eotf(e2 * sp) * 10000.0 / m;
        }
    }

    vec3 rel = (color_matrix * nits) / color_dst_sdr;
    return sign(rel) * pow(abs(rel), vec3(1.0 / 2.2));
}

float rounding_alpha(vec2 coords, vec2 size) {
    vec2 center;
    float radius;

    if (coords.x < corner_radius.x && coords.y < corner_radius.x) {
        radius = corner_radius.x;
        center = vec2(radius, radius);
    } else if (size.x - corner_radius.y < coords.x && coords.y < corner_radius.y) {
        radius = corner_radius.y;
        center = vec2(size.x - radius, radius);
    } else if (size.x - corner_radius.z < coords.x && size.y - corner_radius.z < coords.y) {
        radius = corner_radius.z;
        center = vec2(size.x - radius, size.y - radius);
    } else if (coords.x < corner_radius.w && size.y - corner_radius.w < coords.y) {
        radius = corner_radius.w;
        center = vec2(radius, size.y - radius);
    } else {
        return 1.0;
    }

    float dist = distance(coords, center);
    float half_px = 0.5;
    return 1.0 - smoothstep(radius - half_px, radius + half_px, dist);
}

float hash(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 727.727);
    p3 += dot(p3, p3.xyz + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

void main() {
    if (alpha <= 0.0) {
        discard;
    }

    vec4 color = texture2D(tex, v_coords);
    #if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
    #endif
    if (color.a <= 0.0) {
        discard;
    }

    if (color_tf > 0.0) {
        // buffers are premultiplied; alpha is > 0 here
        color.rgb = color_decode(color.rgb / color.a) * color.a;
    }

    vec3 coords_geo = input_to_geo * vec3(v_coords, 1.0);
    if (coords_geo.x < 0.0 || 1.0 < coords_geo.x || coords_geo.y < 0.0 || 1.0 < coords_geo.y) {
        // Clip outside geometry.
        color = vec4(0.0);
    } else {
        // Apply corner rounding inside geometry.
        color = color * rounding_alpha(coords_geo.xy * geo_size, geo_size);
    }

    if (color.a <= 0.0) {
        discard;
    }

    if (noise > 0.0) {
        // Add noise fx
        // This can be used to achieve a glass look
        float noiseHash = hash(v_coords);
        float noiseAmount = (mod(noiseHash, 1.0) - 0.5);
        color.rgb += noiseAmount * noise;
    }

    // Apply final alpha and tint.
    color *= alpha;

    #if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
    #endif

    gl_FragColor = color;
}
