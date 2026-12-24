// HDR desktop (scRGB, linear, FP16) to display-referred sRGB, averaged in blocks.
// Every pixel is brought into the 0..1 range before it is averaged, so a small highlight
// counts by its area and not by its nits (docs/DECISIONS.md ADR-032).
// Compiled into tone_vs.cso and tone_ps.cso by
// `cargo test -p chroma-engine compile_tone_shader -- --ignored`.

cbuffer Params : register(b0)
{
    uint2 source; // size of the desktop image
    uint2 target; // size of the block image
    float scale;  // 1 / SDR white in scRGB units
    float3 unused;
};

Texture2D<float4> desktop : register(t0);

float4 vs(uint id : SV_VertexID) : SV_Position
{
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

float4 ps(float4 position : SV_Position) : SV_Target
{
    uint2 cell = uint2(position.xy);
    uint2 from = cell * source / target;
    uint2 to = max((cell + 1) * source / target, from + 1);
    float3 sum = 0;
    for (uint y = from.y; y < to.y; y++)
    {
        for (uint x = from.x; x < to.x; x++)
        {
            // max() also turns NaN into 0; colours outside sRGB have negative parts.
            float3 c = min(max(desktop.Load(int3(x, y, 0)).rgb, 0), 65504) * scale;
            // Brighter than white: full brightness, same hue.
            c /= max(1, max(c.r, max(c.g, c.b)));
            sum += c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1 / 2.4) - 0.055;
        }
    }
    uint2 size = to - from;
    return float4(sum / (size.x * size.y), 1);
}
