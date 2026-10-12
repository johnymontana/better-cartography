#include <metal_stdlib>
using namespace metal;

struct ToneWindow { uint width, height; int ox, oy; };
struct ToneParams {
    uint mode, first, count, radius;
    ToneWindow inputs[3];
    uint width, height, table_count, flags;
    int left, top, right, bottom;
    float args[16];
};

inline int tone_index(ToneWindow w, int x, int y) {
    x += w.ox; y += w.oy;
    if (x < 0 || y < 0 || x >= int(w.width) || y >= int(w.height)) return -1;
    return y * int(w.width) + x;
}
inline bool tone_endpoint_le(float hi, float lo, float value) {
    return hi < value || (hi == value && lo <= 0.0f);
}
inline float tone_position(float value, constant ToneParams &p) {
    if (!tone_endpoint_le(p.args[0], p.args[1], value)) return 0.0f;
    if (tone_endpoint_le(p.args[2], p.args[3], value)) return 1.0f;
    return clamp(((value - p.args[0]) - p.args[1]) * p.args[4], 0.0f, 1.0f);
}

// Modes: aerial, curve, levels, clamp, horizontal blur, vertical blur/unsharp,
// blend. Dispatch chunks bound both cell count and neighborhood contributions.
kernel void tone_scalar(
    device const float *a [[buffer(0)]], device const uchar *av [[buffer(1)]],
    device const uchar *af [[buffer(2)]], device const float *b [[buffer(3)]],
    device const uchar *bv [[buffer(4)]], device const uchar *bf [[buffer(5)]],
    device const float *unused_c [[buffer(6)]], device const uchar *unused_cv [[buffer(7)]],
    device const uchar *unused_cf [[buffer(8)]], device float *out [[buffer(9)]],
    device uchar *valid [[buffer(10)]], device uchar *filled [[buffer(11)]],
    device const float *table [[buffer(12)]], constant ToneParams &p [[buffer(13)]],
    uint thread_index [[thread_position_in_grid]]) {
    if (thread_index >= p.count) return;
    uint i = p.first + thread_index;
    int x = int(i % p.width), y = int(i / p.width);
    out[i] = 0.0f; valid[i] = 0; filled[i] = 0;
    int j = tone_index(p.inputs[0], x, y);
    if (j < 0 || !av[j]) return;
    float value = a[j]; uchar provenance = af[j];
    if (p.mode == 0) {
        int k = tone_index(p.inputs[1], x, y);
        if (k < 0 || !bv[k]) return;
        float fog = p.args[5] * (1.0f - tone_position(b[k], p));
        value = (1.0f - fog) * value + fog * p.args[6];
        provenance |= bf[k];
    } else if (p.mode == 1) {
        device const float4 *points = reinterpret_cast<device const float4 *>(table);
        uint lo = 0, hi = p.table_count;
        while (lo < hi) {
            uint mid = lo + (hi - lo) / 2;
            float4 point = points[mid];
            if (tone_endpoint_le(point.x, point.y, value)) lo = mid + 1;
            else hi = mid;
        }
        if (lo == 0) value = points[0].z;
        else if (lo == p.table_count) value = points[lo - 1].z;
        else {
            float4 left = points[lo - 1], right = points[lo];
            float t = clamp(((value - left.x) - left.y) * left.w, 0.0f, 1.0f);
            value = (1.0f - t) * left.z + t * right.z;
        }
    } else if (p.mode == 2) {
        float t = pow(tone_position(value, p), p.args[5]);
        value = (1.0f - t) * p.args[6] + t * p.args[7];
    } else if (p.mode == 3) {
        value = clamp(value, p.args[0], p.args[1]);
    } else {
        bool horizontal = p.mode == 4;
        int radius = int(p.radius);
        if (horizontal ? (x - radius < p.left || x + radius >= p.right)
                       : (y - radius < p.top || y + radius >= p.bottom)) return;
        float sum = 0.0f, correction = 0.0f;
        provenance = 0;
        for (int d = -radius; d <= radius; ++d) {
            int k = tone_index(p.inputs[0], x + (horizontal ? d : 0), y + (horizontal ? 0 : d));
            // Validity includes every declared tap, even an underflowed weight.
            if (k < 0 || !av[k]) return;
            float term = a[k] * table[d + radius] - correction;
            float next = sum + term;
            correction = (next - sum) - term;
            sum = next;
            provenance |= af[k];
        }
        value = sum;
        if (!horizontal && (p.flags & 1u)) {
            int k = tone_index(p.inputs[1], x, y);
            if (k < 0 || !bv[k]) return;
            value = b[k] + p.args[0] * (b[k] - value);
            provenance |= bf[k];
        }
    }
    out[i] = clamp(value, 0.0f, 1.0f); valid[i] = 1; filled[i] = provenance;
}

kernel void tone_blend(
    device const float4 *a [[buffer(0)]], device const uchar *av [[buffer(1)]],
    device const uchar *af [[buffer(2)]], device const float4 *b [[buffer(3)]],
    device const uchar *bv [[buffer(4)]], device const uchar *bf [[buffer(5)]],
    device const float *mask [[buffer(6)]], device const uchar *mv [[buffer(7)]],
    device const uchar *mf [[buffer(8)]], device float4 *out [[buffer(9)]],
    device uchar *valid [[buffer(10)]], device uchar *filled [[buffer(11)]],
    device const float *unused_table [[buffer(12)]], constant ToneParams &p [[buffer(13)]],
    uint thread_index [[thread_position_in_grid]]) {
    if (thread_index >= p.count) return;
    uint i = p.first + thread_index;
    int x = int(i % p.width), y = int(i / p.width);
    out[i] = float4(0.0f); valid[i] = 0; filled[i] = 0;
    int ai = tone_index(p.inputs[0], x, y), bi = tone_index(p.inputs[1], x, y);
    bool mask_present = (p.flags & 1u) != 0;
    int mi = mask_present ? tone_index(p.inputs[2], x, y) : 0;
    bool mask_valid = !mask_present || (mi >= 0 && mv[mi]);
    bool bottom_valid = ai >= 0 && av[ai];
    bool top_valid = bi >= 0 && bv[bi] && mask_valid;
    if (!bottom_valid && !top_valid) return;
    float4 bottom = bottom_valid ? a[ai] : float4(0.0f);
    float4 top = top_valid ? b[bi] : float4(0.0f);
    float mask_value = mask_present ? (mask_valid ? mask[mi] : 0.0f) : 1.0f;
    float factor = p.args[0] * mask_value;
    float alpha_top = top.a * factor, alpha_bottom = bottom.a;
    float alpha = clamp(alpha_top + alpha_bottom * (1.0f - alpha_top), 0.0f, 1.0f);
    float3 cb = alpha_bottom == 0.0f ? float3(0.0f) : bottom.rgb / alpha_bottom;
    float3 cs = top.a == 0.0f ? float3(0.0f) : top.rgb / top.a;
    float3 blended = cs;
    if (p.mode == 1) blended = cb * cs;
    else if (p.mode == 2) blended = cb + cs - cb * cs;
    else if (p.mode == 3) blended = select(1.0f - 2.0f * (1.0f - cb) * (1.0f - cs), 2.0f * cb * cs, cb <= 0.5f);
    float3 rgb = (1.0f - alpha_top) * bottom.rgb + (1.0f - alpha_bottom) * top.rgb * factor + alpha_top * alpha_bottom * blended;
    out[i] = float4(clamp(rgb, float3(0.0f), float3(alpha)), alpha);
    // Logical coverage uses the original f64 opacity's exact endpoint flags;
    // rounding a near-one opacity to 1 must not discard filled provenance.
    bool top_positive = top_valid && top.a > 0.0f && (p.flags & 2u) && mask_value > 0.0f;
    bool top_opaque = top_valid && top.a == 1.0f && (p.flags & 4u) && mask_value == 1.0f;
    bool bottom_contributes = bottom_valid && bottom.a > 0.0f && (!top_opaque || p.mode != 0);
    filled[i] = (bottom_contributes && af[ai]) || (top_positive && (bf[bi] || (mask_present && mf[mi])));
    valid[i] = 1;
}
