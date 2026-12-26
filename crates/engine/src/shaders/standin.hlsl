// The stand-in for a game: a moving picture that costs as much as asked for.
cbuffer C : register(b0) { uint frame; uint work; uint2 pad; };
float4 vs(uint i : SV_VertexID) : SV_Position { return float4(i == 2 ? 3 : -1, i == 1 ? 3 : -1, 0, 1); }
float4 ps(float4 p : SV_Position) : SV_Target {
    float2 q = p.xy * 0.01 + frame * 0.01;
    float v = 0;
    for (uint i = 0; i < work; i++) { v += sin(q.x + v) * cos(q.y - v); q = q.yx * 1.01 + 0.1; }
    // Dark and calm, because this fills a real screen.
    return float4(0.05 + 0.03 * sin(v), 0.06, 0.09 + 0.03 * cos(v), 1);
}
