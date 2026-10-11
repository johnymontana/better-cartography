#include <metal_stdlib>
using namespace metal;
inline float degrees(float v) { return v*57.29577951308232f; }
inline float radians(float v) { return v*0.017453292519943295f; }

// Exactly matches Rust Params, including offsets. All coordinates are local to
// the admitted input tile; absolute grid edges are clamped before conversion.
struct Params {
    uint iw, ih, ow, oh;
    int ox, oy;
    int left, top, right, bottom;
    float inv_denom, z, cos_z, sin_z, cos_a, sin_a;
    uint mode;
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

// A bounded six-term expansion retains the direction of nearly cancelling Horn
// numerators. Inputs and resolution are admitted before dispatch; no subnormal
// products occur in the V1 range. Compile with -fno-fast-math.
inline float2 pair_sum(float a, float b) {
    float s = a+b;
    float b_virtual = s-a;
    return float2(s,(a-(s-b_virtual))+(b-b_virtual));
}
inline float horn_numerator(float a,float b,float c,float d,float e,float f) {
    const float terms[6]={a,-b,2*c,-2*d,e,-f};
    float partials[6]; uint length=0;
    for (uint t=0;t<6;t++) {
        float q=terms[t]; uint next=0;
        for (uint j=0;j<length;j++) {
            float2 sum=pair_sum(q,partials[j]);
            if (sum.y!=0.0f) partials[next++]=sum.y;
            q=sum.x;
        }
        partials[next++]=q; length=next;
    }
    float sum=0;
    for (uint j=0;j<length;j++) sum+=partials[j];
    return sum;
}
inline float lambert(float east,float north,float altitude_sin,float altitude_cos,float azimuth,float z) {
    float scale=max(1.0f,max(abs(east),abs(north)));
    float3 n=float3(east/scale,north/scale,1.0f/scale);
    if (z>=1.0f) n.z/=z; else n.xy*=z;
    return clamp((altitude_sin*n.z-altitude_cos*(n.x*sin(azimuth)+n.y*cos(azimuth)))/length(n),0.0f,1.0f);
}

kernel void physical_shading(
    device const float *height [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    constant Params &p [[buffer(6)]],
    uint2 tid [[thread_position_in_grid]]
) {
    if (tid.x>=p.ow || tid.y>=p.oh) return;
    uint o=tid.y*p.ow+tid.x;
    int x=int(tid.x)+p.ox, y=int(tid.y)+p.oy;
    out[o]=0; out_valid[o]=0; out_filled[o]=0;
    if (x<=p.left || y<=p.top || x>=p.right || y>=p.bottom) return;
    float v[9]; bool f=false;
    for (int dy=-1;dy<=1;dy++) for (int dx=-1;dx<=1;dx++) {
        uint i=uint(y+dy)*p.iw+uint(x+dx);
        if (!valid[i]) return;
        v[(dy+1)*3+dx+1]=height[i]; f|=filled[i]!=0;
    }
    float east=horn_numerator(v[2],v[0],v[5],v[3],v[8],v[6])*p.inv_denom;
    float north=horn_numerator(v[0],v[6],v[1],v[7],v[2],v[8])*p.inv_denom;
    bool flat=east==0.0f && north==0.0f;
    float aspect=atan2(-east,-north);
    if (p.mode==4) {
        float s=max(1.0f,max(abs(east),abs(north)));
        out[o]=degrees(atan2(length(float2(east/s,north/s)),1.0f/s));
    } else if (p.mode==5) {
        if (flat) return;
        float a=degrees(aspect);
        if (a<0.0f) a+=360.0f;
        out[o]=a>=360.0f || a==0.0f ? 0.0f : a;
    } else if (p.mode==3) {
        if (flat) out[o]=p.cos_z;
        else {
            float sum=0,weights=0;
            const float directions[4]={225,270,315,0};
            for (uint j=0;j<4;j++) {
                float a=radians(directions[j]);
                float w=sin(aspect-a); w*=w;
                sum+=w*lambert(east,north,p.cos_z,p.sin_z,a,p.z); weights+=w;
            }
            out[o]=clamp(sum/weights,0.0f,1.0f);
        }
    } else {
        // sin/cos azimuth are passed separately to avoid an atan roundtrip.
        float s=max(1.0f,max(abs(east),abs(north)));
        float3 n=float3(east/s,north/s,1.0f/s);
        if (p.z>=1.0f) n.z/=p.z; else n.xy*=p.z;
        out[o]=clamp((p.cos_z*n.z-p.sin_z*(n.x*p.sin_a+n.y*p.cos_a))/length(n),0.0f,1.0f);
    }
    out_valid[o]=1; out_filled[o]=uchar(f);
}

kernel void legacy_equal_four(
    device const float *height [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    constant Params &p [[buffer(6)]],
    uint2 tid [[thread_position_in_grid]]
) {
    if (tid.x>=p.ow || tid.y>=p.oh) return;
    uint o=tid.y*p.ow+tid.x;
    int x=int(tid.x)+p.ox,y=int(tid.y)+p.oy;
    uint c=sample_index(x,y,p);
    out[o]=0; out_valid[o]=0; out_filled[o]=0;
    if (!valid[c]) return;
    float v[9]; bool f=filled[c];
    for (int dy=-1;dy<=1;dy++) for (int dx=-1;dx<=1;dx++) {
        uint i=sample_index(x+dx,y+dy,p);
        v[(dy+1)*3+dx+1]=valid[i]?height[i]:height[c];
        if (valid[i]) f|=filled[i]!=0;
    }
    float dx=((v[2]-v[0])+2*(v[5]-v[3])+(v[8]-v[6]))*p.inv_denom*p.z;
    float dy=((v[6]-v[0])+2*(v[7]-v[1])+(v[8]-v[2]))*p.inv_denom*p.z;
    float scale=max(1.0f,max(abs(dx),abs(dy)));
    float3 n=float3(dx/scale,dy/scale,1.0f/scale);
    const float angles[4]={225,270,315,360};
    float sum=0;
    for (uint j=0;j<4;j++) {
        float a=radians(450-angles[j]);
        float shade=clamp((p.cos_z*n.z+p.sin_z*(-n.x*cos(a)+n.y*sin(a)))/length(n),0.0f,1.0f);
        sum+=shade/4.0f;
    }
    out[o]=sum; out_valid[o]=1; out_filled[o]=uchar(f);
}

// One positive-weight input per bounded pass. Host uploads the next branch only
// after completion; accumulated validity intersects even for rounded-zero weights.
kernel void combine_shade(
    device const float *shade [[buffer(0)]],
    device const uchar *valid [[buffer(1)]],
    device const uchar *filled [[buffer(2)]],
    device float *out [[buffer(3)]],
    device uchar *out_valid [[buffer(4)]],
    device uchar *out_filled [[buffer(5)]],
    constant Params &p [[buffer(6)]],
    uint2 tid [[thread_position_in_grid]]
) {
    if (tid.x>=p.ow || tid.y>=p.oh) return;
    uint o=tid.y*p.ow+tid.x;
    uint i=(tid.y+uint(p.oy))*p.iw+tid.x+uint(p.ox);
    bool good=out_valid[o]!=0 && valid[i]!=0;
    out[o]=good?clamp(out[o]+p.z*shade[i],0.0f,1.0f):0;
    out_valid[o]=uchar(good);
    out_filled[o]=good?uchar(out_filled[o] | filled[i]):0;
}
