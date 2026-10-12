#include <metal_stdlib>
using namespace metal;

struct GeneralizationParams {
    uint iw, ih, ow, oh;
    int ox, oy;
    uint first, count, mode, radius;
    float sigma_cells, range_sigma, lambda, gradient_threshold, resolution;
};

kernel void elevation_generalization(
    device const float* input [[buffer(0)]],
    device const uchar* valid [[buffer(1)]],
    device const uchar* filled [[buffer(2)]],
    device float* output [[buffer(3)]],
    device uchar* output_valid [[buffer(4)]],
    device uchar* output_filled [[buffer(5)]],
    constant GeneralizationParams& p [[buffer(6)]],
    device const float* weights [[buffer(7)]],
    uint thread_index [[thread_position_in_grid]]) {
    if (thread_index >= p.count) return;
    uint i = p.first + thread_index;
    int x = p.ox + int(i % p.ow), y = p.oy + int(i / p.ow);
    output[i] = 0.0f; output_valid[i] = 0; output_filled[i] = 0;
    int r = p.mode == 1 ? 1 : int(p.radius);
    int rx = p.mode == 3 ? 0 : r, ry = p.mode == 2 ? 0 : r;
    if (x < rx || y < ry || x + rx >= int(p.iw) || y + ry >= int(p.ih)) return;
    uint centre = uint(y) * p.iw + uint(x);
    if (!valid[centre]) return;
    float value = input[centre], sum = 0.0f, correction = 0.0f, denominator = 0.0f;
    uchar provenance = filled[centre];
    if (p.mode == 0) {
        for (int dy = -r; dy <= r; ++dy) {
            for (int dx = -r; dx <= r; ++dx) {
                uint j = uint(y + dy) * p.iw + uint(x + dx);
                if (!valid[j]) return;
                provenance |= filled[j];
                float delta = input[j] - value;
                float sx = float(dx) / p.sigma_cells;
                float sy = float(dy) / p.sigma_cells;
                float range = delta / p.range_sigma;
                float w = exp(-0.5f * (sx*sx + sy*sy + range*range));
                // Kahan accumulation prevents the costlier supports from losing
                // all small relief contributions after the largest neighbour.
                float adjusted = w * delta - correction;
                float next = sum + adjusted;
                correction = (next - sum) - adjusted;
                sum = next;
                denominator += w;
            }
        }
        output[i] = value + sum / denominator;
    } else if (p.mode >= 2) {
        for (int d = -r; d <= r; ++d) {
            uint j = uint(y + (p.mode == 3 ? d : 0)) * p.iw + uint(x + (p.mode == 2 ? d : 0));
            if (!valid[j]) return;
            provenance |= filled[j];
            float term = weights[d+r] * (input[j]-value) - correction;
            float next = sum + term;
            correction = (next-sum)-term;
            sum = next;
        }
        output[i] = value + sum;
    } else {
        const int2 offsets[4] = {int2(0,-1),int2(1,0),int2(0,1),int2(-1,0)};
        for (uint k = 0; k < 4; ++k) {
            uint j = uint(y + offsets[k].y) * p.iw + uint(x + offsets[k].x);
            if (!valid[j]) return;
            provenance |= filled[j];
            float delta = input[j] - value;
            float gradient = (delta / p.resolution) / p.gradient_threshold;
            float flux = delta / (1.0f + gradient*gradient);
            float adjusted = flux - correction;
            float next = sum + adjusted;
            correction = (next - sum) - adjusted;
            sum = next;
        }
        output[i] = value + p.lambda * sum;
    }
    output_valid[i] = 1;
    output_filled[i] = provenance;
}
