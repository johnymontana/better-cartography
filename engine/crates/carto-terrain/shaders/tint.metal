#include <metal_stdlib>
using namespace metal;

struct TintStop {
    float boundary, hi, lo, inverse;
    float4 color;
};
struct TintParams {
    uint iw, ih, ow, oh;
    int ox, oy;
    uint first, count, stops, stepped;
};

kernel void terrain_tint(
    device const float *elevation [[buffer(0)]],
    device const uchar *input_valid [[buffer(1)]],
    device const uchar *input_filled [[buffer(2)]],
    device float4 *out [[buffer(3)]],
    device uchar *valid [[buffer(4)]],
    device uchar *filled [[buffer(5)]],
    device const TintStop *table [[buffer(6)]],
    constant TintParams &p [[buffer(7)]],
    uint thread_index [[thread_position_in_grid]]) {
    if (thread_index >= p.count) return;
    uint i = p.first + thread_index;
    out[i] = float4(0); valid[i] = 0; filled[i] = 0;
    int x = int(i % p.ow) + p.ox, y = int(i / p.ow) + p.oy;
    if (x < 0 || y < 0 || x >= int(p.iw) || y >= int(p.ih)) return;
    uint j = uint(y) * p.iw + uint(x);
    if (!input_valid[j]) return;
    float z = elevation[j];
    uint low = 0, high = p.stops;
    while (low < high) {
        uint middle = low + (high - low) / 2;
        // Host quantization is the exact CPU predicate at every admitted f32
        // sample, including decimal/reference thresholds and exact ties.
        if (z >= table[middle].boundary) low = middle + 1;
        else high = middle;
    }
    float4 color;
    if (low == 0) color = table[0].color;
    else if (p.stepped || low == p.stops) color = table[low - 1].color;
    else {
        TintStop a = table[low - 1], b = table[low];
        float t = clamp(((z - a.hi) - a.lo) * a.inverse, 0.0f, 1.0f);
        color = (1.0f - t) * a.color + t * b.color;
    }
    color = clamp(color, float4(0), float4(1));
    color.rgb = min(color.rgb, float3(color.a));
    out[i] = color; valid[i] = 1; filled[i] = input_filled[j];
}

struct ModulateParams {
    uint cw, ch, sw, sh, ow, oh;
    int cx, cy, sx, sy;
    uint first, count, active;
    float strength, complement;
};
kernel void terrain_modulate_color(
    device const float4 *color [[buffer(0)]],
    device const uchar *cv [[buffer(1)]], device const uchar *cf [[buffer(2)]],
    device const float *shade [[buffer(3)]],
    device const uchar *sv [[buffer(4)]], device const uchar *sf [[buffer(5)]],
    device float4 *out [[buffer(6)]],
    device uchar *valid [[buffer(7)]], device uchar *filled [[buffer(8)]],
    constant ModulateParams &p [[buffer(9)]],
    uint thread_index [[thread_position_in_grid]]) {
    if (thread_index >= p.count) return;
    uint i=p.first+thread_index;
    out[i]=float4(0); valid[i]=0; filled[i]=0;
    int x=int(i%p.ow), y=int(i/p.ow);
    int cx=x+p.cx, cy=y+p.cy;
    if (cx<0 || cy<0 || cx>=int(p.cw) || cy>=int(p.ch)) return;
    uint ci=uint(cy)*p.cw+uint(cx);
    if (!cv[ci]) return;
    float4 result=color[ci]; uchar provenance=cf[ci];
    if (p.active) {
        int sx=x+p.sx, sy=y+p.sy;
        if (sx>=0 && sy>=0 && sx<int(p.sw) && sy<int(p.sh)) {
            uint si=uint(sy)*p.sw+uint(sx);
            if (sv[si]) {
                float factor=p.complement+p.strength*shade[si];
                result.rgb*=factor;
                provenance|=sf[si];
            }
        }
    }
    result.rgb=clamp(result.rgb,float3(0),float3(result.a));
    out[i]=result; valid[i]=1; filled[i]=provenance;
}
