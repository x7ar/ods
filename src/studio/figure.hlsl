// A little 3D animal (or robot) made of round shapes, drawn by walking along each pixel's ray.
cbuffer Pose : register(b0)
{
    float time, mouth, lookX, lookY;
    float who, blink, left, right; // who: 0 cat, 1 bear, 2 rabbit, 3 robot
    float4 fur;
};

float4 vertex(uint i : SV_VertexID, out float2 uv : TEXCOORD) : SV_Position
{
    uv = float2(i == 2 ? 3 : -1, i == 1 ? 3 : -1);
    return float4(uv, 0, 1);
}

float egg(float3 p, float3 r) { float k = length(p / r); return k * (k - 1) / max(length(p / (r * r)), 1e-4); }
float stick(float3 p, float3 a, float3 b, float r)
{
    float3 v = p - a, w = b - a;
    return length(v - w * saturate(dot(v, w) / dot(w, w))) - r;
}
float brick(float3 p, float3 b, float r) { float3 q = abs(p) - b + r; return length(max(q, 0)) + min(max(q.x, max(q.y, q.z)), 0) - r; }
float melt(float a, float b, float k) { float h = max(k - abs(a - b), 0) / k; return min(a, b) - h * h * k * 0.25; }
float3 turn(float3 p, float yaw, float pitch, float roll)
{
    float s, c;
    sincos(yaw, s, c); p.xz = float2(c * p.x - s * p.z, s * p.x + c * p.z);
    sincos(pitch, s, c); p.yz = float2(c * p.y - s * p.z, s * p.y + c * p.z);
    sincos(roll, s, c); p.xy = float2(c * p.x - s * p.y, s * p.x + c * p.y);
    return p;
}
float3 head(float3 p) { return turn(p - float3(0, 0.3 + 0.015 * sin(time * 2.1), 0), -lookX * 0.45, -lookY * 0.3, 0.05 * sin(time * 1.3)); }

// 1 fur, 2 light fur, 3 nose, 4 eyes, 5 mouth, 6 inner ears
float2 pick(float2 a, float d, float m) { return d < a.x ? float2(d, m) : a; }
float2 map(float3 p)
{
    bool robot = who > 2.5;
    float breath = 0.012 * sin(time * 2.1);
    float body = robot ? brick(p - float3(0, -0.62, 0), float3(0.36, 0.36, 0.28), 0.12)
                       : egg(p - float3(0, -0.6, 0), float3(0.42 + breath, 0.5, 0.36 + breath));
    float3 q = head(p), s = float3(abs(q.x), q.yz), b = float3(abs(p.x), p.yz);
    float skull = robot ? brick(q, float3(0.56, 0.42, 0.42), 0.16) : egg(q, float3(0.6, 0.5, 0.5));
    float2 r = float2(melt(body, skull, 0.12), 1);
    float ear = 9;
    float inner = 9;
    if (who < 0.5) {
        float3 e = turn(s - float3(0.36, 0.46, 0), 0, 0, 0.35);
        ear = max(egg(e, float3(0.2, 0.3, 0.1)), -e.y - 0.16);
        inner = egg(e - float3(0, -0.02, 0.07), float3(0.11, 0.18, 0.05));
    } else if (who < 1.5) {
        ear = egg(s - float3(0.42, 0.4, 0), float3(0.19, 0.19, 0.11));
        inner = egg(s - float3(0.42, 0.4, 0.08), float3(0.11, 0.11, 0.05));
    } else if (!robot) {
        float sway = 0.05 * sin(time * 1.7);
        ear = stick(s, float3(0.2, 0.38, 0), float3(0.27 + sway, 0.86, -0.03), 0.105);
        inner = stick(s, float3(0.2, 0.46, 0.075), float3(0.27 + sway, 0.82, 0.045), 0.05);
    } else {
        ear = min(stick(q, float3(0, 0.38, 0), float3(0.02 * sin(time * 3), 0.62, 0), 0.03), egg(s - float3(0.57, 0, 0), float3(0.08, 0.16, 0.16)));
        inner = length(q - float3(0.02 * sin(time * 3), 0.68, 0)) - 0.075;
    }
    r.x = melt(r.x, ear, 0.07);
    r = pick(r, inner, 6);
    // Arms reach for the keys: each goes down with its side of the keyboard.
    float2 lift = float2(left, right);
    [unroll] for (int i = 0; i < 2; i++) {
        float x = i == 0 ? -1 : 1, down = i == 0 ? lift.x : lift.y;
        float3 paw = float3(x * 0.3, -0.56 - 0.13 * down + 0.012 * sin(time * 2.1 + x), 0.42);
        r.x = melt(r.x, stick(p, float3(x * 0.34, -0.4, 0.06), paw, 0.085), 0.06);
        r = pick(r, egg(p - paw, float3(0.115, 0.1, 0.115)), robot ? 6 : 2);
    }
    r.x = min(r.x, egg(b - float3(0.22, -1.04, 0.16), float3(0.16, 0.11, 0.22)));
    if (who < 0.5) {
        float w = 0.16 * sin(time * 1.6);
        r.x = min(r.x, min(stick(p, float3(0.25, -0.92, -0.2), float3(0.62, -0.72, -0.24), 0.065), stick(p, float3(0.62, -0.72, -0.24), float3(0.68 + w, -0.3, -0.24), 0.065)));
    }
    if (robot) {
        r = pick(r, brick(q - float3(0, 0, 0.36), float3(0.44, 0.29, 0.1), 0.1), 3);
        r = pick(r, egg(s - float3(0.19, 0.06, 0.45), float3(0.075, 0.11 * (1 - 0.88 * blink), 0.04)), 5);
        r = pick(r, brick(q - float3(0, -0.15, 0.455), float3(0.12, 0.016 + 0.05 * mouth, 0.02), 0.014), 5);
        return r;
    }
    r = pick(r, egg(q - float3(0, -0.15, 0.4), float3(0.21, 0.15, 0.15)), 2);
    r = pick(r, egg(q - float3(0, -0.07, 0.535), float3(0.055, 0.038, 0.035)), 3);
    r = pick(r, egg(s - float3(0.225, 0.07, 0.42), float3(0.085, 0.115 * (1 - 0.9 * blink), 0.06)), 4);
    r = pick(r, egg(q - float3(0, -0.195 - 0.03 * mouth, 0.51), float3(0.05 + 0.03 * mouth, 0.012 + 0.065 * mouth, 0.05)), 5);
    return r;
}

float4 pixel(float4 at : SV_Position, float2 uv : TEXCOORD) : SV_Target
{
    float3 from = float3(0, 0.02, 4.4), ray = normalize(float3(uv * 1.27, -4.4));
    float t = 3.2, close = 1;
    float2 hit = 0;
    bool found = false;
    [loop] for (int i = 0; i < 72 && t < 5.8; i++) {
        hit = map(from + ray * t);
        close = min(close, hit.x / t);
        if (hit.x < 0.0012) { found = true; break; }
        t += hit.x * 0.9;
    }
    // Rays that just miss still count a little, which keeps the outline smooth.
    float cover = found ? 1 : saturate(1 - close / 0.0016);
    if (cover <= 0) return 0;
    float3 p = from + ray * t, n = 0;
    [unroll] for (int k = 0; k < 4; k++) {
        float3 e = 0.5773 * (2 * float3(((k + 3) >> 1) & 1, (k >> 1) & 1, k & 1) - 1);
        n += e * map(p + 0.002 * e).x;
    }
    n = normalize(n);
    float3 q = head(p), s = float3(abs(q.x), q.yz);
    float3 light = lerp(fur.rgb, 1, 0.72);
    float3 c = fur.rgb;
    float shine = 0.12, glow = 0;
    bool robot = who > 2.5;
    int m = (int)round(hit.y);
    if (m == 1 && !robot) {
        // The belly, and the cheeks.
        c = lerp(c, light, smoothstep(1.05, 0.9, length((p.xy - float2(0, -0.64)) / float2(0.27, 0.34))) * step(0, p.z));
        c = lerp(c, float3(1, 0.45, 0.5), 0.5 * smoothstep(0.12, 0.02, length(s.xy - float2(0.38, -0.09))) * step(0, q.z));
    }
    if (m == 1 && robot) shine = 0.6;
    if (m == 2) c = light;
    if (m == 3) { c = robot ? float3(0.03, 0.04, 0.07) : float3(0.28, 0.12, 0.13); shine = 0.8; }
    if (m == 4) {
        c = float3(0.03, 0.025, 0.035);
        shine = 0.9;
        c = lerp(c, 1, smoothstep(0.034, 0.026, length(s.xy - float2(0.205, 0.115))) * (1 - blink));
    }
    if (m == 5) { c = robot ? float3(0.35, 0.95, 1) : float3(0.45, 0.08, 0.12); glow = robot ? 1 : 0; }
    if (m == 6) { c = robot ? float3(1, 0.45, 0.35) : float3(1, 0.62, 0.66); glow = robot && p.y > 0.7 ? 0.5 + 0.5 * mouth : 0; }
    c *= c;
    float3 key = normalize(float3(-0.45, 0.8, 0.75));
    float shade = saturate(map(p + n * 0.14).x / 0.14 * 0.7 + 0.3);
    float day = pow(saturate(dot(n, key) * 0.5 + 0.5), 1.4);
    float3 lit = c * (day * float3(1.15, 1.08, 1) + 0.24 * float3(0.75, 0.85, 1.1) * (0.6 + 0.4 * n.y)) * shade;
    lit += shine * pow(saturate(dot(n, normalize(key - ray))), 42);
    lit += 0.3 * pow(1 - saturate(dot(n, -ray)), 3) * lerp(c, 1, 0.4) * shade;
    lit = lerp(lit, c * 1.25, glow);
    return float4(sqrt(saturate(lit)) * cover, cover);
}
