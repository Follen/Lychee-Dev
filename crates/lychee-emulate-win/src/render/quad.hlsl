cbuffer Run : register(b0) {
    float2 viewport;
    uint blend_mode;
    uint address_mode;
    uint resources;
    float3 padding;
};

Texture2D base_texture : register(t0);
Texture2D mask0 : register(t1);
Texture2D mask1 : register(t2);
SamplerState linear_clamp : register(s0);

static const uint BASE = 1, MASK0 = 2, MASK1 = 4, GLYPH_COVERAGE = 8;
static const uint FLAG_CIRCLE_CLIP = 0x100;
static const uint FLAG_COOLDOWN_SWIPE = 0x200;
static const uint FLAG_MASK_LUMINANCE = 0x800;
static const uint FLAG_COOLDOWN_REVERSE = 0x1000;
static const uint FLAG_MASK1_LUMINANCE = 0x2000;
static const uint DISABLE = 0, ALPHA_KEY = 2, ADD = 3, MOD = 4, MOD2X = 5;
static const float3 REC709 = float3(0.2126, 0.7152, 0.0722);

struct Vertex {
    float2 xy : POSITION;
    float2 uv : TEXCOORD0;
    float4 tint : COLOR;
    float2 local : TEXCOORD1;
    float2 mask_uv0 : TEXCOORD2;
    float2 mask_uv1 : TEXCOORD3;
    float4 uv_rect : TEXCOORD4;
    uint flags : FLAGS;
    float desaturation : TEXCOORD5;
    float progress : TEXCOORD6;
};

struct Pixel {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
    float4 tint : COLOR;
    float2 local : TEXCOORD1;
    float2 mask_uv0 : TEXCOORD2;
    float2 mask_uv1 : TEXCOORD3;
    nointerpolation float4 uv_rect : TEXCOORD4;
    nointerpolation uint flags : FLAGS;
    float desaturation : TEXCOORD5;
    float progress : TEXCOORD6;
};

Pixel vs_main(Vertex v) {
    Pixel o;
    o.position = float4(v.xy / viewport * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = v.uv;
    o.tint = v.tint;
    o.local = v.local;
    o.mask_uv0 = v.mask_uv0;
    o.mask_uv1 = v.mask_uv1;
    o.uv_rect = v.uv_rect;
    o.flags = v.flags;
    o.desaturation = v.desaturation;
    o.progress = v.progress;
    return o;
}

float3 encode_srgb(float3 v) {
    return v <= 0.0031308 ? 12.92 * v : 1.055 * pow(max(v, 0), 1.0 / 2.4) - 0.055;
}

float3 decode_srgb(float3 v) {
    return v <= 0.04045 ? v / 12.92 : pow(max((v + 0.055) / 1.055, 0), 2.4);
}

float coverage(float4 mask, bool luminance) {
    return luminance ? min(mask.a, dot(mask.rgb, REC709)) : mask.a;
}

float4 sample_mip(float2 uv, float4 bounds, uint level) {
    uint width, height, levels;
    base_texture.GetDimensions(level, width, height, levels);
    float2 inset = min(0.5 / float2(width, height), 0.5 * (bounds.zw - bounds.xy));
    return base_texture.SampleLevel(linear_clamp, clamp(uv, bounds.xy + inset, bounds.zw - inset), level);
}

float4 sample_base(Pixel p) {
    uint width, height, levels;
    base_texture.GetDimensions(0, width, height, levels);
    float2 span = p.uv_rect.zw - p.uv_rect.xy;
    float2 tile = float2(
        (address_mode & 1) ? frac(p.uv.x) : saturate(p.uv.x),
        (address_mode & 2) ? frac(p.uv.y) : saturate(p.uv.y));
    float2 uv = p.uv_rect.xy + tile * span;
    if (resources & GLYPH_COVERAGE) {
        float2 size = float2(width, height);
        int2 pixel = clamp(floor(uv * size), round(p.uv_rect.xy * size), round(p.uv_rect.zw * size) - 1);
        float c = base_texture.Load(int3(pixel, 0)).r;
        float alpha = lerp(c, decode_srgb(c.xxx).r, dot(p.tint.rgb, REC709));
        return float4(1, 1, 1, alpha);
    }
    // Compute derivatives before wrapping so tile seams do not select a coarser mip.
    float2 texels = span * float2(width, height);
    float rho = max(length(ddx(p.uv) * texels), length(ddy(p.uv) * texels));
    float lod = clamp(log2(max(rho, 1.0)), 0, levels - 1);
    uint level = (uint)lod;
    float4 low = sample_mip(uv, p.uv_rect, level);
    if (frac(lod) > 0) {
        low = lerp(low, sample_mip(uv, p.uv_rect, level + 1), frac(lod));
    }
    return low;
}

float4 ps_main(Pixel p) : SV_TARGET {
    float4 texel = (resources & BASE) ? sample_base(p) : 1;
    float3 display = saturate(encode_srgb(texel.rgb) * p.tint.rgb);
    float3 rgb = decode_srgb(display);
    rgb = lerp(rgb, dot(rgb, REC709), saturate(p.desaturation));

    float cov = 1;
    float2 centered = p.local * 2 - 1;
    if (p.flags & FLAG_CIRCLE_CLIP) {
        cov *= 1 - smoothstep(0.96, 1, length(centered));
    }
    if (p.flags & FLAG_COOLDOWN_SWIPE) {
        float dx = (p.flags & FLAG_COOLDOWN_REVERSE) ? -centered.x : centered.x;
        float angle = atan2(dx, -centered.y);
        if (frac(angle / 6.2831853 + 1) < saturate(p.progress)) discard;
    }
    if (resources & MASK0) {
        cov *= coverage(mask0.Sample(linear_clamp, p.mask_uv0), (p.flags & FLAG_MASK_LUMINANCE) != 0);
    }
    if (resources & MASK1) {
        cov *= coverage(mask1.Sample(linear_clamp, p.mask_uv1), (p.flags & FLAG_MASK1_LUMINANCE) != 0);
    }
    if (blend_mode == MOD || blend_mode == MOD2X) {
        float neutral = blend_mode == MOD ? 1.0 : 0.5;
        return float4(lerp(neutral, rgb, cov), 1);
    }
    float alpha = texel.a * p.tint.a * cov;
    if (blend_mode == ALPHA_KEY) {
        clip(alpha - 0.5);
        return float4(rgb, 1);
    }
    if (blend_mode == DISABLE) return float4(rgb, alpha);
    return float4(rgb * alpha, blend_mode == ADD ? 0 : alpha);
}
