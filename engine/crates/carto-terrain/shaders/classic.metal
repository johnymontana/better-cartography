#include <metal_stdlib>
using namespace metal;

// Exactly matches Rust Params, including offsets. All coordinates are local to
// the admitted input tile; absolute grid edges are clamped before conversion.
struct Params {
    uint iw, ih, ow, oh;
    int ox, oy;
    int left, top, right, bottom;
    float inv_denom, z, cos_z, sin_z, cos_a, sin_a;
};

inline uint sample_index(int x, int y, constant Params &p) {
    return uint(clamp(y, p.top, p.bottom)) * p.iw
        + uint(clamp(x, p.left, p.right));
}

kernel void classic(
    device const float *height [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    constant Params &p [[buffer(6)]],
    uint2 tid [[thread_position_in_grid]]
) {
    if (tid.x >= p.ow || tid.y >= p.oh) return;
    uint o = tid.y * p.ow + tid.x;
    int x = int(tid.x) + p.ox;
    int y = int(tid.y) + p.oy;
    uint c = sample_index(x, y, p);
    out[o] = 0;
    out_valid[o] = 0;
    out_filled[o] = 0;
    if (!valid[c]) return;

    float v[9];
    bool f = filled[c];
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            uint i = sample_index(x + dx, y + dy, p);
            v[(dy + 1) * 3 + dx + 1] = valid[i] ? height[i] : height[c];
            if (valid[i]) f |= filled[i] != 0;
        }
    }
    // Subtract pairs first: avoids cancellation from a large common elevation.
    float dx = ((v[2] - v[0]) + 2 * (v[5] - v[3]) + (v[8] - v[6]))
        * p.inv_denom * p.z;
    float dy = ((v[6] - v[0]) + 2 * (v[7] - v[1]) + (v[8] - v[2]))
        * p.inv_denom * p.z;
    float scale = max(1.0f, max(abs(dx), abs(dy)));
    float3 n = float3(dx / scale, dy / scale, 1.0f / scale);
    float shade = (p.cos_z * n.z + p.sin_z * (-n.x * p.cos_a + n.y * p.sin_a))
        / length(n);
    out[o] = clamp(shade, 0.0f, 1.0f);
    out_valid[o] = 1;
    out_filled[o] = uchar(f);
}

kernel void shade_color(
    device const float *shade [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float4 *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    constant Params &p [[buffer(6)]],
    uint2 tid [[thread_position_in_grid]]
) {
    if (tid.x >= p.ow || tid.y >= p.oh) return;
    uint o = tid.y * p.ow + tid.x;
    uint i = (tid.y + uint(p.oy)) * p.iw + tid.x + uint(p.ox);
    bool good = valid[i] != 0;
    out[o] = good ? float4(shade[i], shade[i], shade[i], 1) : float4(0);
    out_valid[o] = uchar(good);
    out_filled[o] = good ? filled[i] : 0;
}
