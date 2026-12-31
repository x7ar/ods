// An HDR picture of the screen as an ordinary one, close to what the eye sees on the screen.
Texture2D<float4> screen : register(t0);
cbuffer Light : register(b0)
{
    float white; // Ordinary white, and the brightest the screen can show. 1 is 80 nits in both.
    float peak;
};

float4 hdr_vertex(uint i : SV_VertexID) : SV_Position { return float4(i == 2 ? 3 : -1, i == 1 ? 3 : -1, 0, 1); }

float4 hdr_pixel(float4 at : SV_Position) : SV_Target
{
    // What lies outside of ordinary colours is negative.
    float3 c = max(screen.Load(int3(at.xy, 0)).rgb / white, 0);
    // Up to here everything stays as it is. What is brighter shares the rest, up to the peak.
    const float knee = 0.8;
    float top = max(c.r, max(c.g, c.b));
    if (top > knee)
    {
        float x = (top - knee) / (1 - knee), most = max((peak / white - knee) / (1 - knee), 1);
        // The same for all three, so that a colour keeps its hue.
        c *= (knee + (1 - knee) * min(x * (1 + x / (most * most)) / (1 + x), 1)) / top;
    }
    c = saturate(c);
    return float4(c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1 / 2.4) - 0.055, 1);
}
