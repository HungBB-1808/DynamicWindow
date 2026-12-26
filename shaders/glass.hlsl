// Vẽ viên thuốc: bóng đổ, thân kính (mờ hoặc lỏng) và viền sáng.
// Đầu ra là màu đã nhân alpha. Mọi độ dài tính bằng pixel thật.
cbuffer Params : register(b0) {
    float2 canvas;     // kích thước vùng vẽ
    float2 center;     // tâm viên thuốc
    float2 halfSize;
    float  radius;
    float  liquid;     // 0 = kính mờ (Windows làm mờ nền), 1 = kính lỏng
    float  scale;      // DPI / 96
    float  frostTint;  // độ đậm lớp phủ khi dùng kính mờ
    float  open;       // 0 thu gọn, 1 mở rộng
    float  drop;       // 0 viên thuốc, 1 giọt nước dính vào mép trên màn hình
    float  clipUp;     // chỉ dùng ở phía CPU
};
Texture2D    desktop : register(t0);
SamplerState smp     : register(s0);

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float sdBox(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}

// Giọt nước: hai hình tròn to nhỏ nối bằng tiếp tuyến, tức một tam giác ngược bo mềm.
float sdTear(float2 q) {
    float r1 = halfSize.x * 0.62, r2 = halfSize.y * 0.62, len = max(halfSize.y * 2 - r2, 1);
    q.x = abs(q.x);
    float b = clamp((r1 - r2) / len, -0.95, 0.95), a = sqrt(1 - b * b);
    float k = dot(q, float2(-b, a));
    if (k < 0) return length(q) - r1;
    if (k > a * len) return length(q - float2(0, len)) - r2;
    return dot(q, float2(a, b)) - r1;
}

float smin(float a, float b, float k) {
    float h = max(k - abs(a - b), 0) / k;
    return min(a, b) - h * h * k * 0.25;
}

// Khoảng cách tới thân đảo. `edge`: cho mép trên màn hình hút giọt nước, tạo hai vai cong.
float body_(float2 p, bool edge) {
    float d = sdBox(p, halfSize, radius);
    if (drop <= 0.001) return d;
    float2 q = float2(p.x, p.y + center.y);
    float t = sdTear(q);
    if (edge) t = smin(t, q.y, 20 * scale);
    return lerp(d, t, drop);
}

// Hướng ra ngoài của mép gần nhất.
float2 edgeNormal(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    float2 n = (q.x > 0 && q.y > 0) ? normalize(q) : (q.x > q.y ? float2(1, 0) : float2(0, 1));
    return n * float2(p.x < 0 ? -1 : 1, p.y < 0 ? -1 : 1);
}

static const float GOLDEN = 2.39996323;

float3 blurred(float2 pos, float2 shift, float spread, float r) {
    float lod = log2(max(r * 0.55, 1));
    float3 sum = 0;
    [unroll] for (int i = 0; i < 12; i++) {
        float s, c;
        sincos(i * GOLDEN, s, c);
        float2 at = pos + float2(c, s) * sqrt((i + 0.5) / 12.0) * r;
        // Tán sắc nhẹ: đỏ bẻ ít hơn, xanh bẻ nhiều hơn.
        sum.r += desktop.SampleLevel(smp, (at + shift * (1 - spread)) / canvas, lod).r;
        sum.g += desktop.SampleLevel(smp, (at + shift) / canvas, lod).g;
        sum.b += desktop.SampleLevel(smp, (at + shift * (1 + spread)) / canvas, lod).b;
    }
    return sum / 12.0;
}

float4 ps(float4 sv : SV_Position) : SV_Target {
    float2 p = sv.xy - center;
    float d = body_(p, true);
    float cover = saturate(0.5 - d);

    float sigma = lerp(5, 13, open) * scale;
    float ds = max(body_(p - float2(0, lerp(2, 7, open) * scale), false), 0);
    float shadow = lerp(0.22, 0.34, open) * exp(-ds * ds / (2 * sigma * sigma));
    if (cover <= 0) return float4(0, 0, 0, shadow);

    float2 n = edgeNormal(p, halfSize, radius);
    [branch] if (drop > 0.001) {
        float2 g = float2(body_(p + float2(0.7, 0), true) - body_(p - float2(0.7, 0), true),
                          body_(p + float2(0, 0.7), true) - body_(p - float2(0, 0.7), true));
        n = g / max(length(g), 1e-4);
    }
    const float3 ink = float3(0.045, 0.05, 0.065);
    float tone = lerp(frostTint, 0.88, drop);
    float4 body = float4(ink * tone, tone);

    [branch] if (liquid > 0.001) {
        // Mép kính vát cong: càng sát mép, tia sáng càng bị kéo về tâm.
        float bevel = min(halfSize.y * 0.85, 30 * scale);
        float t = saturate(1 + d / bevel);
        float bend = 1 - sqrt(saturate(1 - t * t));
        float2 shift = -n * bend * bevel * 1.25;
        float3 c = blurred(sv.xy, shift, 0.10, lerp(7.5, 1.6, t * t) * scale);

        float grey = dot(c, float3(0.2126, 0.7152, 0.0722));
        c = lerp(grey.xxx, c, 1.25);
        // Nền càng sáng thì kính càng đậm, để chữ trắng luôn đọc được.
        float avg = dot(desktop.SampleLevel(smp, center / canvas, 8).rgb, float3(0.2126, 0.7152, 0.0722));
        float tint = lerp(0.24, 0.66, smoothstep(0.2, 0.85, max(avg, grey))) * lerp(1, 0.75, t * t);
        c = lerp(saturate(c), ink, tint);
        // Ánh sáng loang vào từ mép trên.
        c += 0.07 * saturate(-n.y) * t * t;
        body = lerp(body, float4(c, 1), liquid);
    }

    // Viền sáng mảnh, mạnh nhất ở hai góc đối nhau.
    float facing = pow(abs(dot(n, normalize(float2(-0.55, -0.83)))), 3);
    float line_ = smoothstep(-1.7 * scale, -0.4 * scale, d);
    float rim = line_ * (0.10 + 0.50 * facing) + exp(d / (4.5 * scale)) * 0.10 * facing * liquid;
    body = body * (1 - rim) + rim;

    // Nhiễu rất nhẹ để dải màu không bị phân bậc.
    float noise = frac(52.9829189 * frac(dot(sv.xy, float2(0.06711056, 0.00583715)))) - 0.5;
    body.rgb = clamp(body.rgb + noise / 255, 0, body.a);

    return body * cover + float4(0, 0, 0, shadow) * (1 - cover);
}
