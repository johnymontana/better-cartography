#include <metal_stdlib>
using namespace metal;
// Inputs are immutable typed fields. Host rounds hard range endpoints inward to
// the representable f32 set; no threshold epsilon or derivative recomputation.
struct MaskParams {
    uint aw, ah, bw, bh, ow, oh;
    int ax, ay, bx, by;
    uint mode, flat, radius;
    float low, high;
};
static bool mask_index(uint2 p, uint width, uint height, int ox, int oy, thread uint &i) {
    int x = int(p.x) + ox, y = int(p.y) + oy;
    if (x < 0 || y < 0 || uint(x) >= width || uint(y) >= height) return false;
    i = uint(y) * width + uint(x); return true;
}
kernel void mask_point(
    device const float *a [[buffer(0)]], device const uchar *av [[buffer(1)]],
    device const uchar *af [[buffer(2)]], device const float *b [[buffer(3)]],
    device const uchar *bv [[buffer(4)]], device const uchar *bf [[buffer(5)]],
    device float *out [[buffer(6)]], device uchar *valid [[buffer(7)]],
    device uchar *filled [[buffer(8)]], constant MaskParams &q [[buffer(13)]],
    uint2 p [[thread_position_in_grid]]) {
    if (p.x >= q.ow || p.y >= q.oh) return;
    uint o = p.y * q.ow + p.x, i = 0, j = 0;
    out[o] = 0; valid[o] = 0; filled[o] = 0;
    if (!mask_index(p,q.aw,q.ah,q.ax,q.ay,i) || !av[i]) return;
    float x = a[i], y = 0; uchar provenance = af[i];
    bool is_aspect = q.mode == 6 || q.mode == 7 || q.mode == 8;
    if (q.mode >= 2 && q.mode <= 8 && !(is_aspect && x == 0)) {
        if (!mask_index(p,q.bw,q.bh,q.bx,q.by,j) || !bv[j]) return;
        y = b[j]; provenance |= bf[j];
    }
    float z = 0;
    switch (q.mode) {
        case 0: z = (x >= q.low && x <= q.high) ? 1 : 0; break;
        case 1: z = 1-x; break;
        case 2: z = max(x,y); break;
        case 3: z = min(x,y); break;
        case 4: z = min(x,1-y); break;
        case 5: z = (1-y)*x+y; break;
        case 6: z = x == 0 ? q.flat : (y >= q.low && y <= q.high); break;
        case 7: z = x == 0 ? q.flat : (y >= q.low || y <= q.high); break;
        case 8: z = x == 0 ? q.flat : 1; break;
    }
    out[o] = z; valid[o] = 1; filled[o] = provenance;
}
kernel void mask_feather_horizontal(
    device const float *a [[buffer(0)]], device const uchar *av [[buffer(1)]],
    device const uchar *af [[buffer(2)]], device const float *weights [[buffer(9)]],
    device float *tmp [[buffer(10)]], device uchar *valid [[buffer(11)]],
    device uchar *filled [[buffer(12)]], constant MaskParams &q [[buffer(13)]],
    uint2 p [[thread_position_in_grid]]) {
    if (p.x >= q.ow || p.y >= q.oh + 2*q.radius) return;
    uint o = p.y*q.ow+p.x, i = 0;
    tmp[o]=0;valid[o]=0;filled[o]=0;
    float sum=0; uchar provenance=0;
    for(uint d=0;d<=2*q.radius;d++) {
        if(!mask_index(p,q.aw,q.ah,q.ax+int(d)-int(q.radius),q.ay-int(q.radius),i) || !av[i]) return;
        sum += weights[d]*a[i]; provenance |= af[i];
    }
    tmp[o]=sum;valid[o]=1;filled[o]=provenance;
}
kernel void mask_feather_vertical(
    device float *out [[buffer(6)]], device uchar *valid [[buffer(7)]],
    device uchar *filled [[buffer(8)]], device const float *weights [[buffer(9)]],
    device const float *tmp [[buffer(10)]], device const uchar *tv [[buffer(11)]],
    device const uchar *tf [[buffer(12)]], constant MaskParams &q [[buffer(13)]],
    uint2 p [[thread_position_in_grid]]) {
    if(p.x>=q.ow || p.y>=q.oh) return;
    uint o=p.y*q.ow+p.x;out[o]=0;valid[o]=0;filled[o]=0;
    float sum=0;uchar provenance=0;
    for(uint d=0;d<=2*q.radius;d++) {
        uint i=(p.y+d)*q.ow+p.x;if(!tv[i]) return;
        sum += weights[d]*tmp[i];provenance |= tf[i];
    }
    out[o]=clamp(sum,0.0f,1.0f);valid[o]=1;filled[o]=provenance;
}
