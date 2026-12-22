// Each axis lookup comes from the same exact grid as CPU capture. One tap
// describes nearest, two describe bilinear, and area adds equal inner taps.
struct Span {
    start: u32,
    end: u32,
    first: f32,
    inner: f32,
    last: f32,
}

struct Shape {
    size: vec2u,
    transpose_axes: u32,
    slices: u32,
    bgra: u32,
    calibrated: u32,
    matrix: array<vec4f, 3>,
    luminance: vec4f,
}

struct Transfer {
    decoded: array<f32, 256>,
    encoded: array<u32, 4096>,
}

@group(0) @binding(0) var desktop: texture_2d<f32>;
@group(0) @binding(1) var<uniform> force_opaque: u32;
@group(0) @binding(2) var<storage, read> transfer: Transfer;
@group(1) @binding(0) var<uniform> shape: Shape;
@group(1) @binding(1) var<storage, read> spans: array<Span>;
@group(1) @binding(2) var<storage, read_write> pixels: array<u32>;

fn weight(span: Span, index: u32) -> f32 {
    return select(select(span.inner, span.last, index + 1u == span.end),
                  span.first, index == span.start);
}

// Apply LED calibration before spatial filtering, just as the CPU reducer
// does. SDR has unit headroom and no highlight curve.
fn calibrate(rgb: vec3f) -> vec3f {
    let exposed = rgb * shape.luminance.w;
    let intensity = dot(shape.luminance.xyz, exposed);
    if intensity <= 1.1920929e-7 {
        return vec3f(0.0);
    }
    let neutral = min(intensity, 1.0);
    let transformed = vec3f(dot(shape.matrix[0].xyz, exposed),
                            dot(shape.matrix[1].xyz, exposed),
                            dot(shape.matrix[2].xyz, exposed)) * (neutral / intensity);
    let lo = min(transformed.r, min(transformed.g, transformed.b));
    let hi = max(transformed.r, max(transformed.g, transformed.b));
    if hi - lo <= 1.0e-5 {
        return vec3f(neutral);
    }
    var scale = 1.0;
    if lo < 0.0 {
        scale = neutral / (neutral - lo);
    }
    if hi > 1.0 {
        scale = min(scale, (1.0 - neutral) / (hi - neutral));
    }
    return saturate(vec3f(neutral) + (transformed - neutral) * scale);
}

fn linear_pixel(x: u32, y: u32) -> vec4f {
    let texel = textureLoad(desktop, vec2u(x, y), 0);
    let codes = vec3u(round(texel.rgb * 255.0));
    var rgb = vec3f(transfer.decoded[codes.r], transfer.decoded[codes.g],
                    transfer.decoded[codes.b]);
    if shape.calibrated != 0u {
        rgb = calibrate(rgb);
    }
    return vec4f(rgb, texel.a);
}

fn store_pixel(pixel: vec2u, sample: vec4f) {
    let value = saturate(sample);
    let bins = vec3u(select(value.rgb, value.bgr, shape.bgra != 0u) * 4095.0 + 0.5);
    let alpha = select(u32(value.a * 255.0 + 0.5), 255u, force_opaque != 0u);
    pixels[pixel.y * shape.size.x + pixel.x] =
        transfer.encoded[bins.r] | (transfer.encoded[bins.g] << 8u) |
        (transfer.encoded[bins.b] << 16u) | (alpha << 24u);
}

// Large footprints use a first dispatch with one lane per partial sum.
// A middle dispatch folds large sets down to two groups of sums per pixel.
// The final dispatch consumes those sums, one invocation per finished pixel.
// Only the packed output at the front of the buffer crosses back to the CPU.
@compute @workgroup_size(8, 8)
fn reduce(@builtin(global_invocation_id) id: vec3u,
          @builtin(workgroup_id) group: vec3u,
          @builtin(num_workgroups) groups: vec3u,
          @builtin(local_invocation_index) lane: u32) {
    let partial = groups.z > 1u;
    let pixel = select(id.xy, group.xy, partial);
    if any(pixel >= shape.size) { return; }
    let row = shape.size.x + pixel.y;
    let x_span = spans[select(pixel.x, row, shape.transpose_axes != 0u)];
    let y_span = spans[select(row, pixel.x, shape.transpose_axes != 0u)];
    let scratch = shape.size.x * shape.size.y +
                  (pixel.y * shape.size.x + pixel.x) * shape.slices * 4u;
    var sum = vec4f(0.0);
    if partial {
        let start = group.z * 64u + lane;
        if start >= shape.slices { return; }
        if groups.z == 2u && shape.slices > 128u {
            // Each lane owns a disjoint sequence and overwrites its first sum.
            for (var part = start; part < shape.slices; part += 128u) {
                let i = scratch + part * 4u;
                sum += bitcast<vec4f>(vec4u(pixels[i], pixels[i+1u], pixels[i+2u], pixels[i+3u]));
            }
        } else {
            let width = x_span.end - x_span.start;
            let dx = shape.slices % width;
            let dy = shape.slices / width;
            var x = x_span.start + start % width;
            var y = y_span.start + start / width;
            while y < y_span.end {
                sum += linear_pixel(x, y) * (weight(x_span, x) * weight(y_span, y));
                x += dx;
                y += dy;
                if x >= x_span.end {
                    x -= width;
                    y++;
                }
            }
        }
        let i = scratch + start * 4u;
        let value = bitcast<vec4u>(sum);
        pixels[i] = value.x;
        pixels[i+1u] = value.y;
        pixels[i+2u] = value.z;
        pixels[i+3u] = value.w;
        return;
    }
    if shape.slices > 1u {
        for (var part = 0u; part < min(shape.slices, 128u); part++) {
            let i = scratch + part * 4u;
            sum += bitcast<vec4f>(vec4u(pixels[i], pixels[i+1u], pixels[i+2u], pixels[i+3u]));
        }
    } else {
        for (var y = y_span.start; y < y_span.end; y++) {
            var row = vec4f(0.0);
            for (var x = x_span.start; x < x_span.end; x++) {
                row += linear_pixel(x, y) * weight(x_span, x);
            }
            sum += row * weight(y_span, y);
        }
    }
    store_pixel(pixel, sum);
}
