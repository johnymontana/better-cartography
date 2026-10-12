#include <metal_stdlib>
using namespace metal;

// Scalars/arrays deliberately match repr(C), without float3 alignment padding.
struct IlluminationEntry {
    int dx, dy, weights[3];
    float fraction[2], inverse_distance[2];
};
struct IlluminationParams {
    uint iw, ih, ow, oh;
    int ox, oy;
    uint first, count, mode, table_count, radial_count, directions;
    int quantum_exponent;
    float factor_hi[3], factor_lo[3];
    float curvature_scale, base_azimuth, sin_altitude, cos_altitude;
    float z_factor, turn_radians, inverse_horn[2];
};
inline float2 il_sum(float a, float b) {
    float s = a + b, bv = s - a;
    return float2(s, (a - (s - bv)) + (b - bv));
}
inline float2 il_add(float2 a, float2 b) {
    float2 s = il_sum(a.x, b.x);
    return il_sum(s.x, (s.y + a.y) + b.y);
}
inline float2 il_multiply(float2 a, float2 b) {
    float p = a.x * b.x;
    float e = fma(a.x, b.x, -p);
    return il_sum(p, ((e + a.x * b.y) + a.y * b.x) + a.y * b.y);
}
inline float2 il_integer_pair(long value) {
    float high = float(value);
    // Host bounds leave three sign bits of headroom, including rounded high.
    return float2(high, float(value - long(high)));
}
inline float il_scaled_integer(long value, float high, float low) {
    float2 product = il_multiply(il_integer_pair(value), float2(high, low));
    return product.x + product.y;
}
inline long il_quantized(float value, int exponent) {
    if (value == 0.0f) return 0;
    uint bits = as_type<uint>(value);
    int shift = int((bits >> 23) & 255) - 127 - 23 - exponent;
    long significand = long((bits & 0x7fffff) | 0x800000);
    long magnitude = shift >= 0 ? significand << uint(shift) : significand >> uint(-shift);
    return (bits & 0x80000000) ? -magnitude : magnitude;
}
inline bool il_index(int x, int y, constant IlluminationParams &p, thread uint &index) {
    if (x < 0 || y < 0 || x >= int(p.iw) || y >= int(p.ih)) return false;
    index = uint(y) * p.iw + uint(x);
    return true;
}
inline void il_error(device atomic_uint *error) {
    atomic_store_explicit(error, 1u, memory_order_relaxed);
}
inline float il_turn(float3 h, constant IlluminationParams &p) {
    float scale = max(abs(h.x), max(abs(h.y), abs(h.z)));
    if (scale == 0.0f) return 0.0f;
    float3 n = h / scale;
    float xx = n.x * n.x + n.z * n.z;
    float yy = n.y * n.y + n.z * n.z;
    float xy = n.z * (n.x + n.y);
    float trace = xx + yy;
    float q = length(float2(xx - yy, 2.0f * xy));
    float root = sqrt(trace);
    float normalizer = max(scale, p.curvature_scale);
    float numerator = root * (scale / normalizer);
    float confidence = numerator / (numerator + p.curvature_scale / normalizer);
    float east = sin(p.base_azimuth), north = cos(p.base_azimuth);
    float weight = clamp((q - ((xx - yy) * (east * east - north * north) + 4.0f * xy * east * north)) / (2.0f * trace), 0.0f, 1.0f);
    return p.turn_radians * confidence * weight;
}
inline float il_lambert(float east, float north, float turn, constant IlluminationParams &p) {
    float scale = max(1.0f, max(abs(east), abs(north)));
    float3 n = float3(east / scale, north / scale, 1.0f / scale);
    if (p.z_factor >= 1.0f) n.z /= p.z_factor; else n.xy *= p.z_factor;
    float azimuth = p.base_azimuth + turn;
    return clamp((p.sin_altitude * n.z - p.cos_altitude * (n.x * sin(azimuth) + n.y * cos(azimuth))) / length(n), 0.0f, 1.0f);
}

kernel void terrain_illumination(
    device const float *height [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    device const IlluminationEntry *table [[buffer(6)]],
    device atomic_uint *error [[buffer(7)]],
    constant IlluminationParams &p [[buffer(8)]],
    uint tid [[thread_position_in_grid]]) {
    if (tid >= p.count) return;
    uint o = p.first + tid;
    out[o] = 0; out_valid[o] = 0; out_filled[o] = 0;
    int x = int(o % p.ow) + p.ox, y = int(o / p.ow) + p.oy;
    uint centre;
    if (!il_index(x, y, p, centre) || !valid[centre]) return;
    bool provenance = filled[centre] != 0;
    float value;
    if (p.mode == 0) {
        long c = il_quantized(height[centre], p.quantum_exponent);
        long sums[3] = {0, 0, 0};
        for (uint j = 0; j < p.table_count; j++) {
            IlluminationEntry entry = table[j];
            uint a, b;
            // Zero-weight contributors remain strict validity/provenance inputs.
            if (!il_index(x + entry.dx, y + entry.dy, p, a) || !valid[a]
                || !il_index(x - entry.dx, y - entry.dy, p, b) || !valid[b]) return;
            provenance |= filled[a] != 0 || filled[b] != 0;
            long delta = (il_quantized(height[a], p.quantum_exponent) - c)
                + (il_quantized(height[b], p.quantum_exponent) - c);
            for (uint k = 0; k < 3; k++) sums[k] += delta * long(entry.weights[k]);
        }
        float3 h;
        for (uint k = 0; k < 3; k++) h[k] = il_scaled_integer(sums[k], p.factor_hi[k], p.factor_lo[k]);
        if (!all(isfinite(h)) || (sums[0] != 0 && h.x == 0.0f)
            || (sums[1] != 0 && h.y == 0.0f) || (sums[2] != 0 && h.z == 0.0f)) { il_error(error); return; }
        long z[9];
        for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) {
            uint i;
            if (!il_index(x + dx, y + dy, p, i) || !valid[i]) return;
            z[(dy + 1) * 3 + dx + 1] = il_quantized(height[i], p.quantum_exponent);
            provenance |= filled[i] != 0;
        }
        long e = (z[2] - z[0]) + 2 * (z[5] - z[3]) + (z[8] - z[6]);
        long n = (z[0] - z[6]) + 2 * (z[1] - z[7]) + (z[2] - z[8]);
        float east = il_scaled_integer(e, p.inverse_horn[0], p.inverse_horn[1]);
        float north = il_scaled_integer(n, p.inverse_horn[0], p.inverse_horn[1]);
        value = il_lambert(east, north, il_turn(h, p), p);
    } else {
        float2 sky = float2(0);
        for (uint d = 0; d < p.directions; d++) {
            float horizon = 0;
            for (uint radial = 0; radial < p.radial_count; radial++) {
                IlluminationEntry entry = table[d * p.radial_count + radial];
                float z[4];
                for (uint k = 0; k < 4; k++) {
                    uint i;
                    if (!il_index(x + entry.dx + int(k % 2), y + entry.dy + int(k / 2), p, i) || !valid[i]) return;
                    z[k] = height[i]; provenance |= filled[i] != 0;
                }
                float2 top = il_add(float2(z[0], 0), il_multiply(il_sum(z[1], -z[0]), float2(entry.fraction[0], 0)));
                float2 bottom = il_add(float2(z[2], 0), il_multiply(il_sum(z[3], -z[2]), float2(entry.fraction[0], 0)));
                float2 blend = il_add(top, il_multiply(il_add(bottom, -top), float2(entry.fraction[1], 0)));
                // Match the reference's declared one final f32 interpolated sample.
                float interpolated = blend.x + blend.y;
                float2 slope = il_multiply(il_sum(interpolated, -height[centre]), float2(entry.inverse_distance[0], entry.inverse_distance[1]));
                float s = slope.x + slope.y;
                if (!isfinite(s)) { il_error(error); return; }
                horizon = max(horizon, s);
            }
            float inv = 1.0f / length(float2(1.0f, horizon));
            float visible = (inv / (1.0f + horizon * inv)) * inv;
            if (!isfinite(visible) || visible <= 0.0f) { il_error(error); return; }
            sky = il_add(sky, float2(visible, 0));
        }
        value = clamp((sky.x + sky.y) / float(p.directions), 0.0f, 1.0f);
        if (value == 0.0f) { il_error(error); return; }
    }
    if (!isfinite(value)) { il_error(error); return; }
    out[o] = value; out_valid[o] = 1; out_filled[o] = uchar(provenance);
}
