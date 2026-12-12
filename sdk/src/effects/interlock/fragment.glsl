#version 300 es
precision highp float;

out vec4 fragColor;

uniform vec2 iResolution;
uniform float iTravel;
uniform vec3 iBlades;
uniform vec3 iAccent;
uniform float iAudioOpening;
uniform float iAudioStrike;
uniform float iAudioPosition;
uniform float iAudioNotch;

float band(float distance, float width, float aa) {
    return 1.0 - smoothstep(width - aa, width + aa, abs(distance));
}

void main() {
    vec2 p = 2.0 * gl_FragCoord.xy / iResolution - 1.0;
    float y = abs(p.y);

    // One folded edge cut through both shutters. The middle stays vertical
    // across two keyboard rows, the outer teeth oppose each other on a ring.
    float tooth = clamp((y - 0.22) * 1.15, 0.0, 0.27)
                - clamp((y - 0.54) * 1.15, 0.0, 0.48);
    float gap = 0.014 + (0.28 + iTravel * 0.01) * iAudioOpening;
    float d = abs(p.x - sign(p.y) * tooth) - gap;
    float aa = max(fwidth(d) * 0.55, 0.001);
    float edge = band(d - 0.082, 0.082, aa);
    float shoulder = band(d - 0.286, 0.105, aa);
    float rail = band(d - 0.525, 0.078, aa) + band(d - 0.81, 0.092, aa);
    float bevel = 1.0 - smoothstep(0.032, 0.17, d);
    float light = (0.84 + 0.16 * iAudioStrike) * (1.0 - 0.28 * y);
    vec3 shadow = iBlades * vec3(0.8, 0.28, 1.0);
    vec3 blade = iBlades * edge * (0.67 + 0.33 * bevel);
    blade += shadow * (shoulder * (1.0 - d) + 0.4 * rail);
    blade *= light;

    // Cut a black channel around the passing notch to keep the two hues apart.
    float slot = max(y - 0.26, abs(p.x - iAudioPosition + p.y * 0.31) - 0.18);
    slot += 0.23 * (1.0 - iAudioNotch);
    float softness = max(fwidth(slot) * 0.55, 0.001);
    float cut = 1.0 - smoothstep(0.04 - softness, 0.04 + softness, slot);
    float notch = 1.0 - smoothstep(-softness, softness, slot);
    vec3 color = blade * (1.0 - cut) + iAccent * notch * iAudioNotch;
    fragColor = vec4(color, 1.0);
}
