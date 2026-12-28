// A figure from a file. Its corners follow bones; the light is the same as for the built-in figures.
cbuffer Frame : register(b0)
{
    float3 middle; float scale;
    float2 turned; float mouth, blink;
    float fades, hop, far, rest;
};
cbuffer Look : register(b1)
{
    float4 color;
    float3 glow; float cutoff;
    float textured, unlit, toon, solid;
};
StructuredBuffer<float4x4> bones : register(t0);
Texture2D picture : register(t0);
SamplerState smooth_ : register(s0);

struct From
{
    float3 at : POSITION; float3 normal : NORMAL; float2 uv : TEXCOORD0; float4 color : COLOR;
    uint4 bones : BLENDINDICES; float4 weights : BLENDWEIGHT; float3 mouth : TEXCOORD1; float3 blink : TEXCOORD2;
};
struct To { float4 at : SV_Position; float3 normal : NORMAL; float2 uv : TEXCOORD0; float4 color : COLOR; float3 place : TEXCOORD1; };

float3 turn(float3 p) { return float3(turned.y * p.x + turned.x * p.z, p.y, turned.y * p.z - turned.x * p.x); }

To model_vertex(From v)
{
    float4 at = float4(v.at + v.mouth * mouth + v.blink * blink, 1);
    float3 p = 0, n = 0;
    [unroll] for (int i = 0; i < 4; i++) {
        float4x4 m = bones[v.bones[i]];
        p += mul(m, at).xyz * v.weights[i];
        n += mul((float3x3)m, v.normal) * v.weights[i];
    }
    p = turn((p - middle) * scale) + float3(0, hop, 0);
    To o;
    float w = far - p.z, near = 0.5, end = far * 2;
    o.at = float4(p.xy * far, (w - near) * end / (end - near), w);
    o.normal = turn(n);
    o.uv = v.uv;
    o.color = v.color;
    o.place = p;
    return o;
}

float4 model_pixel(To i, bool front : SV_IsFrontFace) : SV_Target
{
    float4 c = color * i.color;
    if (textured > 0) c *= picture.Sample(smooth_, i.uv);
    if (solid > 0) c.a = 1;
    if (cutoff > 0) { clip(c.a - cutoff); c.a = 1; }
    float3 n = normalize(i.normal) * (front ? 1 : -1), ray = normalize(i.place - float3(0, 0, far));
    float3 key = normalize(float3(-0.45, 0.8, 0.75));
    float side = dot(n, key);
    float3 lit;
    if (toon > 0) {
        // Drawn people have one soft edge between light and shade.
        lit = c.rgb * lerp(float3(0.70, 0.62, 0.72), 1.04, smoothstep(-0.12, 0.16, side + 0.1));
        lit += c.rgb * 0.22 * smoothstep(0.55, 0.95, 1 + dot(n, ray));
    } else {
        float day = pow(saturate(side * 0.5 + 0.5), 1.4);
        lit = c.rgb * (day * float3(1.15, 1.08, 1) + 0.24 * float3(0.75, 0.85, 1.1) * (0.6 + 0.4 * n.y));
        lit += 0.10 * pow(saturate(dot(n, normalize(key - ray))), 42);
        lit += 0.3 * pow(1 - saturate(dot(n, -ray)), 3) * lerp(c.rgb, 1, 0.3);
    }
    if (unlit > 0) lit = c.rgb;
    lit += glow;
    // Cut off in the middle of a body, a hard edge would look like a mistake.
    float a = c.a * (fades > 0 ? smoothstep(-1, -1 + fades * 2, i.place.y * far / (far - i.place.z)) : 1);
    return float4(pow(saturate(lit), 1 / 2.2) * a, a);
}
