// GPU programs for scaling the captured image and drawing the mouse pointer.
// Compile with build.sh after editing.

cbuffer Params : register(b0) {
    float4 place;   // where to draw: left, top, right, bottom in clip space
    float4 source;  // which part of the image: left, top, width, height in 0..1
    float4 info;    // image size in pixels (xy), source pixels per output pixel (zw)
};
Texture2D image : register(t0);
SamplerState point_sampler : register(s0);
SamplerState linear_sampler : register(s1);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };

V vs(uint id : SV_VertexID) {
    float2 c = float2(id & 1, id >> 1);
    V o;
    o.uv = source.xy + c * source.zw;
    o.pos = float4(lerp(place.x, place.z, c.x), lerp(place.y, place.w, c.y), 0, 1);
    return o;
}

// One to one, for the pointer and for screens that need no scaling.
float4 copy(V i) : SV_Target { return image.Sample(point_sampler, i.uv); }

// Averages the area each output pixel covers, then sharpens by subtracting a wider average. Works
// for any reduction and keeps thin lines and text clear. Eight reads per pixel.
float4 scale(V i) : SV_Target {
    float2 px = info.zw / info.xy;
    float2 a = px * 0.25;
    float2 b = px * 0.80;
    float4 near = image.Sample(linear_sampler, i.uv + float2(-a.x, -a.y)) + image.Sample(linear_sampler, i.uv + float2(a.x, -a.y))
                + image.Sample(linear_sampler, i.uv + float2(-a.x, a.y)) + image.Sample(linear_sampler, i.uv + float2(a.x, a.y));
    float4 far = image.Sample(linear_sampler, i.uv + float2(-b.x, 0)) + image.Sample(linear_sampler, i.uv + float2(b.x, 0))
               + image.Sample(linear_sampler, i.uv + float2(0, -b.y)) + image.Sample(linear_sampler, i.uv + float2(0, b.y));
    return saturate(near * 0.36 - far * 0.11);
}
