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

uniform float invert;
uniform float color_mode;

// 1.0 or 2.0: the texture is the HDR intermediate (BT.709 primaries, or wider
// ones with the wide-gamut setting, gamma 2.2 with the sign kept, 1.0 = SDR
// white) and the output is in a BT.2020 container: PQ for 1.0, HLG for 2.0.
uniform float hdr_mode;
// luminance of SDR white in cd/m^2
uniform float sdr_nits;
// brightest luminance sent to the display in cd/m^2
uniform float peak_nits;
// intermediate primaries -> BT.2020 (linear)
uniform mat3 gamut_matrix;
// hdr_mode 2.0: the system gamma an HLG display with the nominal peak
// peak_nits applies (cosmic_comp_color::tf::hlg_system_gamma)
uniform float hlg_gamma;

vec3 pq_encode(vec3 nits) {
    const float m1 = 0.1593017578125;
    const float m2 = 78.84375;
    const float c1 = 0.8359375;
    const float c2 = 18.8515625;
    const float c3 = 18.6875;
    vec3 y = pow(clamp(nits / 10000.0, 0.0, 1.0), vec3(m1));
    return pow((c1 + c2 * y) / (1.0 + c3 * y), vec3(m2));
}

// cosmic_comp_color::pipeline::encode_hlg_output: the display's OOTF
// backwards (display light -> scene light), then the OETF.
vec3 hlg_encode(vec3 nits) {
    vec3 d = nits / peak_nits;
    float yd = dot(d, vec3(0.2627, 0.6780, 0.0593));
    vec3 scene = vec3(0.0);
    if (yd > 0.0) {
        scene = clamp(d * pow(yd, (1.0 - hlg_gamma) / hlg_gamma), 0.0, 1.0);
    }
    vec3 low = sqrt(3.0 * scene);
    // the logarithm's argument is only above 0 where this branch is taken
    vec3 high = 0.17883277 * log(max(12.0 * scene - 0.28466892, 1e-6)) + 0.559910729529562;
    return mix(low, high, step(1.0 / 12.0, scene));
}

#if defined(ICC)
// hdr_mode 3.0: the output is an SDR display with an ICC profile. The texture
// is the same intermediate as above with 1.0 = the display's white;
// gamut_matrix is intermediate primaries -> the display's own (linear).
//
// What the display is sent for a linear value l of one of its channels, the
// profile's curve backwards and then its calibration (vcgt), at
// l^(1/2.2) = k / 128: entry k, kept as column k % 3 of matrix k / 3
// (cosmic_comp_color::pipeline::IccEncode).
uniform mat3 icc_lut[43];

vec3 icc_point(float k) {
    // k is a whole number; the half keeps a division that comes out a hair
    // low from landing in the matrix before
    float m = floor((k + 0.5) / 3.0);
    return icc_lut[int(m)][int(k - 3.0 * m + 0.5)];
}

vec3 icc_encode(vec3 color) {
    vec3 lin = sign(color) * pow(abs(color), vec3(2.2));
    // what is outside of the display's gamut is clipped
    vec3 device = clamp(gamut_matrix * lin, 0.0, 1.0);
    vec3 t = pow(device, vec3(1.0 / 2.2)) * 128.0;
    vec3 k = min(floor(t), 127.0);
    vec3 f = t - k;
    return vec3(
        mix(icc_point(k.r).r, icc_point(k.r + 1.0).r, f.r),
        mix(icc_point(k.g).g, icc_point(k.g + 1.0).g, f.g),
        mix(icc_point(k.b).b, icc_point(k.b + 1.0).b, f.b)
    );
}
#endif

vec3 hdr_encode(vec3 color) {
    // linear light, relative to SDR white. Values outside of 0..1 are colours
    // outside of BT.709 or brighter than SDR white.
    vec3 lin = sign(color) * pow(abs(color), vec3(2.2));
    vec3 nits = lin * sdr_nits;
    // intermediate primaries -> BT.2020
    nits = clamp(gamut_matrix * nits, 0.0, peak_nits);
    if (hdr_mode == 2.0) {
        return hlg_encode(nits);
    }
    return pq_encode(nits);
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

    // First invert then filter

    if (invert == 1.0) {
        // highlights invert to black, not to negative light
        color.rgb = 1.0 - clamp(color.rgb, 0.0, 1.0);
    }

    if (color_mode == 1.0) {        // greyscale
        float value = (color.r + color.g + color.b) / 3.0;
        color = vec4(value, value, value, color.a);
    } else if (color_mode >= 2.0) {
        float L = (17.8824 * color.r) + (43.5161 * color.g) + (4.11935 * color.b);
	    float M = (3.45565 * color.r) + (27.1554 * color.g) + (3.86714 * color.b);
    	float S = (0.0299566 * color.r) + (0.184309 * color.g) + (1.46709 * color.b);

        float l, m, s;
        if (color_mode == 2.0) { // Protanopia
            l = 0.0 * L + 2.02344 * M + -2.52581 * S;
		    m = 0.0 * L + 1.0 * M + 0.0 * S;
		    s = 0.0 * L + 0.0 * M + 1.0 * S;
        } else if (color_mode == 3.0) { // Deuteranopia
            l = 1.0 * L + 0.0 * M + 0.0 * S;
            m = 0.494207 * L + 0.0 * M + 1.24827 * S;
            s = 0.0 * L + 0.0 * M + 1.0 * S; 
        } else if (color_mode == 4.0) { // Tritanopia
            l = 1.0 * L + 0.0 * M + 0.0 * S;
            m = 0.0 * L + 1.0 * M + 0.0 * S;
            s = -0.395913 * L + 0.801109 * M + 0.0 * S; 
        } else {
            // unknown
            l = L;
            m = M;
            s = S;
        }

        vec3 error;
        error.r = (0.0809444479 * l) + (-0.130504409 * m) + (0.116721066 * s);
        error.g = (-0.0102485335 * l) + (0.0540193266 * m) + (-0.113614708 * s);
        error.b = (-0.000365296938 * l) + (-0.00412161469 * m) + (0.693511405 * s);

        vec3 diff = color.rgb - error;
        vec3 correction;
        correction.r = 0.0;
        correction.g = (diff.r * 0.7) + (diff.g * 1.0);
        correction.b =  (diff.r * 0.7) + (diff.b * 1.0);

        color.rgb += correction;
    }

#if defined(ICC)
    if (hdr_mode == 3.0) {
        color.rgb = icc_encode(color.rgb);
    } else
#endif
    if (hdr_mode >= 1.0) {
        color.rgb = hdr_encode(color.rgb);
    }

    // re-multiply
    color.rgb *= color.a;

    gl_FragColor = color;
}