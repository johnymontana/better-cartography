#include <metal_stdlib>
using namespace metal;

// Compiled with MTLMathModeSafe. Preserve product and sum residuals across
// translation into film space and subtract the pixel centre before rounding.
float2 transform(float3 p, float4 high, float4 low) {
    float sum = high.w;
    float error = low.w;
    for (uint i = 0; i < 3; i++) {
        float product = p[i] * high[i];
        float next = sum + product;
        float added = next - sum;
        error += fma(p[i], high[i], -product) + p[i] * low[i];
        error += (sum - (next - added)) + (product - added);
        sum = next;
    }
    float result = sum + error;
    return float2(result, (sum - result) + error);
}

kernel void projectGrid(device const float *heights [[buffer(0)]],
                        device float4 *film [[buffer(1)]],
                        device float2 *residual [[buffer(2)]],
                        constant float4 *m [[buffer(3)]],
                        uint2 pos [[thread_position_in_grid]],
                        uint2 size [[threads_per_grid]]) {
    uint i = pos.y * size.x + pos.x;
    float3 p = float3(float(pos.x), heights[i], float(pos.y));
    float2 x = transform(p, m[0], m[1]);
    float2 y = transform(p, m[2], m[3]);
    film[i] = float4(x.x, y.x, transform(p, m[4], m[5]).x, 0);
    residual[i] = float2(x.y, y.y);
}

// Keep the translation residual even for faces spanning hundreds of pixels.
float4 relative(float2 xy, float2 lo, float2 pixel) {
    float2 h = xy - pixel;
    float2 b = h - xy;
    float2 l = ((xy - (h - b)) - (pixel + b)) + lo;
    float2 s = h + l;
    return float4(s, (h - s) + l);
}

// Reverse traversal of a shared edge negates the determinant. Compensate
// both products before subtracting for almost edge-on surfaces.
float edge(float4 a, float4 b) {
    float2 p = a.xy * b.yx;
    float2 err = fma(a.xy, b.yx, -p) + (a.zw * b.yx + a.xy * b.wz);
    return (p.x - p.y) + (err.x - err.y);
}

kernel void preview(device const float4 *film [[buffer(0)]],
                    device const float2 *residual [[buffer(1)]],
                    device const uint *bins [[buffer(2)]],
                    device const uchar4 *colors [[buffer(3)]],
                    device uint2 *hits [[buffer(4)]],
                    device uchar4 *pixels [[buffer(5)]],
                    constant uint4 &params [[buffer(6)]],
                    uint2 pos [[thread_position_in_grid]]) {
    uint cell = pos.x / 16 + (pos.y / 16) * params.y;
    uint width = params.x;
    float2 pixel = float2(pos) + 0.5;
    uint winner = 0xffffffffu;
    float depth = INFINITY;
    float4 rgba = 0;
    // Each bin is in ascending original primitive order, including gaps
    // in the numbering. Ties keep the first face and voids stay uncovered.
    for (uint j = bins[cell]; j < bins[cell + 1]; j++) {
        uint id = bins[j];
        uint quad = id >> 1;
        uint a = quad + quad / (width - 1);
        uint b = a + ((id & 1) ? width + 1 : 1);
        uint c = a + ((id & 1) ? width : width + 1);
        float4 u = relative(film[a].xy, residual[a], pixel);
        float4 v = relative(film[b].xy, residual[b], pixel);
        float4 w = relative(film[c].xy, residual[c], pixel);
        float x = edge(v,w), y = edge(w,u), z = edge(u,v);
        if (min(x,min(y,z)) < 0 && max(x,max(y,z)) > 0) continue;
        float sum = x + y + z;
        if (sum == 0) continue;
        float scale = dot(abs(u.xy), abs(v.yx)) + dot(abs(v.xy), abs(w.yx))
                    + dot(abs(w.xy), abs(u.yx));
        if (abs(sum) < 1e-6f * scale) {
            // A finite but unreliable depth must never become a pick.
            // The host will discard the entire result and resolve on CPU.
            winner = 0xfffffffeu;
            break;
        }
        float d = film[a].z + ((film[b].z - film[a].z)*y + (film[c].z - film[a].z)*z) / sum;
        if (d >= depth) continue;
        winner = id;
        depth = d;
        float4 base = float4(colors[a]);
        rgba = base + ((float4(colors[b]) - base)*y + (float4(colors[c]) - base)*z) / sum;
    }
    uint i = pos.y * params.z + pos.x;
    hits[i] = uint2(winner, as_type<uint>(depth));
    pixels[i] = uchar4(clamp(floor(rgba + 0.5f), 0.0f, 255.0f));
}
