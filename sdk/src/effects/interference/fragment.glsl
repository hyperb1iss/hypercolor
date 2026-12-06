#version 300 es
// Interference: every held contact is a wave emitter that draws hard flat
// bands. Bands from different emitters cancel where they cross, so two
// emitters draw a crisp two-tone moire.
precision highp float;

out vec4 fragColor;

uniform vec2 iResolution;

// Per emitter: xy in canvas-height units (y down), z the wavefront radius,
// w the radius the train's tail has reached since the press lifted.
uniform vec4 uEmitters[8];
uniform float uEmitterAmps[8];
uniform float uEmitterCount;

// Every control needs its uniform declared for the build's binding check.
// The frame hook reads the controls itself and derives the u-prefixed
// uniforms below from them.
uniform int iPalette;
uniform float iWavelength;
uniform float iWaveSpeed;
uniform float iReach;
uniform float iBrightness;
uniform int iListen;

// 2*pi / wavelength, in canvas-height units.
uniform float uWaveNumber;
// Distance at which a train has thinned to nothing.
uniform float uCarry;
uniform vec3 uToneA;
uniform vec3 uToneB;

// A band is lit where its wave rises above LOBE, so bands are a little
// narrower than the dark between them.
const float LOBE = 0.2;

void main() {
    vec2 uv = gl_FragCoord.xy / iResolution;
    vec2 p = vec2(uv.x * iResolution.x / iResolution.y, 1.0 - uv.y);
    float px = 1.0 / iResolution.y;
    // One pixel of travel changes a wave by at most this much.
    // Held under the threshold, so a wave of zero strength is always dark,
    // however few pixels a band spans.
    float edge = min(uWaveNumber * px * 0.75 + 1e-4, LOBE * 0.9);

    // Bands cancel where an even number of trains cross, so every edge in
    // the frame stays an arc of a circle and half of any crossing is dark.
    float lit = 0.0;
    vec3 tone = vec3(0.0);
    for (int i = 0; i < 8; i++) {
        if (float(i) >= uEmitterCount) break;
        vec4 emitter = uEmitters[i];
        float amp = abs(uEmitterAmps[i]);
        float d = distance(p, emitter.xy);
        // The train lives between its tail and its front, with hard ends.
        float train = (1.0 - smoothstep(emitter.z - px, emitter.z + px, d)) * smoothstep(emitter.w - px, emitter.w + px, d);
        // Full strength for most of the reach, then the bands thin out and
        // stop before they shrink to hairlines.
        float carry = 1.0 - smoothstep(0.5 * uCarry, uCarry, d);
        carry *= step(LOBE * 1.7, amp * carry);
        // Phase is pinned to the front, so the leading edge is always a crest.
        float wave = amp * carry * sin(uWaveNumber * (emitter.z - d));
        float band = train * smoothstep(LOBE - edge, LOBE + edge, wave);
        // Each press keeps its own tone, carried in the sign of its amplitude.
        tone = mix(tone, uEmitterAmps[i] < 0.0 ? uToneB : uToneA, band);
        lit = lit + band - 2.0 * lit * band;
    }

    fragColor = vec4(tone * lit, 1.0);
}
