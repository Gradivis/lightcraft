// Separable resample with precomputed taps (`lightcraft_raster::resample::weights`, uploaded):
// table[3i..3i+3] = (first source index, tap count, weight offset), weights stored as f32 bits.
// Bindings: src, table (u32), dst.

// Horizontal. P: sw, h, dw, nc.
@compute @workgroup_size(16, 16)
fn resize_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let sw = pu(0u);
    let h = pu(1u);
    let dw = pu(2u);
    let nc = pu(3u);
    let x = g.x;
    let y = g.y;
    if (x >= dw || y >= h) {
        return;
    }
    let lo = table[3u * x];
    let cnt = table[3u * x + 1u];
    let off = table[3u * x + 2u];
    for (var c = 0u; c < nc; c++) {
        var acc = 0.0;
        for (var k = 0u; k < cnt; k++) {
            acc = acc + src[(y * sw + lo + k) * nc + c] * bitcast<f32>(table[off + k]);
        }
        dst[(y * dw + x) * nc + c] = acc;
    }
}

// Vertical. P: w, sh, dh, nc.
@compute @workgroup_size(16, 16)
fn resize_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let sh = pu(1u);
    let dh = pu(2u);
    let nc = pu(3u);
    let x = g.x;
    let y = g.y;
    if (x >= w || y >= dh) {
        return;
    }
    let lo = table[3u * y];
    let cnt = table[3u * y + 1u];
    let off = table[3u * y + 2u];
    for (var c = 0u; c < nc; c++) {
        var acc = 0.0;
        for (var k = 0u; k < cnt; k++) {
            acc = acc + src[((lo + k) * w + x) * nc + c] * bitcast<f32>(table[off + k]);
        }
        dst[(y * w + x) * nc + c] = acc;
    }
}

// `Filter::Lanczos3Held` (`resample::held`): table[5i..5i+5] = (first source index, tap count, weight offset, first and
// end tap of those within one output pixel). P: as above, then the lobes' limit (f32 bits).
fn lobe_tap(s: f32, mean: f32) -> f32 {
    let limit = max(mean, mean * bitcast<f32>(pu(4u)));
    if (s <= limit) {
        return s;
    }
    if (mean > 0.0) {
        return mean + (limit - mean) * (limit / s);
    }
    return mean;
}

// `at`: the first tap in `src`; `stride`: from one tap to the next.
fn held(entry: u32, at: u32, stride: u32) -> f32 {
    let cnt = table[entry + 1u];
    let off = table[entry + 2u];
    let first = table[entry + 3u];
    let end = table[entry + 4u];
    var lo = src[at + first * stride];
    var hi = lo;
    var acc = 0.0;
    var sum = 0.0;
    for (var k = first; k < end; k++) {
        let s = src[at + k * stride];
        let w = bitcast<f32>(table[off + k]);
        lo = min(lo, s);
        hi = max(hi, s);
        acc = acc + s * w;
        sum = sum + w;
    }
    let mean = acc / sum;
    for (var k = 0u; k < first; k++) {
        acc = acc + lobe_tap(src[at + k * stride], mean) * bitcast<f32>(table[off + k]);
    }
    for (var k = end; k < cnt; k++) {
        acc = acc + lobe_tap(src[at + k * stride], mean) * bitcast<f32>(table[off + k]);
    }
    return min(max(acc, lo), hi);
}

@compute @workgroup_size(16, 16)
fn resize_held_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let sw = pu(0u);
    let h = pu(1u);
    let dw = pu(2u);
    let nc = pu(3u);
    if (g.x >= dw || g.y >= h) {
        return;
    }
    let entry = 5u * g.x;
    for (var c = 0u; c < nc; c++) {
        dst[(g.y * dw + g.x) * nc + c] = held(entry, (g.y * sw + table[entry]) * nc + c, nc);
    }
}

@compute @workgroup_size(16, 16)
fn resize_held_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let dh = pu(2u);
    let nc = pu(3u);
    if (g.x >= w || g.y >= dh) {
        return;
    }
    let entry = 5u * g.y;
    for (var c = 0u; c < nc; c++) {
        dst[(g.y * w + g.x) * nc + c] = held(entry, (table[entry] * w + g.x) * nc + c, w * nc);
    }
}

// The colour of the second picture (`table`, as f32 bits) laid on the brightness of the first (`resample::colour_on`).
// P: w, h, `COLOUR_FADE` (f32 bits).
@compute @workgroup_size(16, 16)
fn resize_colour(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    if (g.x >= w || g.y >= pu(1u)) {
        return;
    }
    let i = (g.y * w + g.x) * 3u;
    let luma = vec3<f32>(0.2627, 0.678, 0.0593);
    let colour = vec3<f32>(bitcast<f32>(table[i]), bitcast<f32>(table[i + 1u]), bitcast<f32>(table[i + 2u]));
    let sharp = vec3<f32>(src[i], src[i + 1u], src[i + 2u]);
    let to = dot(luma, sharp);
    let from_ = dot(luma, colour);
    let least = min(min(colour.x, colour.y), colour.z);
    let change = to - from_;
    let below = min(least, 0.0);
    var scale = 1.0;
    if (from_ > 0.0) {
        let strongest = max(max(colour.x, colour.y), colour.z);
        let part = min(bitcast<f32>(pu(4u)) * -below / strongest, 1.0);
        let off = abs(sharp - colour * clamp(to / from_, 0.0, 4.0));
        let noise = min(-below * (part * part) * (part * part), max(max(off.x, off.y), off.z));
        let unit = max(max(from_, abs(change)), noise);
        let f = from_ / unit;
        let d = change / unit;
        let n = noise / unit;
        let moved = max(abs(max(max(sharp.x, sharp.y), sharp.z) - strongest), abs(change));
        let limit = bitcast<f32>(pu(5u)) * (moved / strongest);
        let by = d * f / (f * f + bitcast<f32>(pu(2u)) * d * d + bitcast<f32>(pu(3u)) * n * n);
        scale = 1.0 + min(max(by, -limit), limit);
    }
    // (last: it may take the strongest channel down further than `limit`)
    if (from_ > least) {
        scale = min(scale, max(to - 2.0 * below, 0.0) / (from_ - least));
    }
    let out = colour * scale + vec3<f32>(to - from_ * scale);
    dst[i] = out.x;
    dst[i + 1u] = out.y;
    dst[i + 2u] = out.z;
}
