cbuffer Run : register(b0) {
    float2 viewport;
    uint blend_mode;
    uint address_mode;
    uint resources;
    uint filter_mode;
    uint base_wrap;
    uint mask_wrap;
};

cbuffer Post : register(b1) {
    float contrast;
    float brightness;
    float gamma;
    uint colorblind_mode;
    float colorblind_strength;
    float3 post_pad;
};

Texture2D base_texture : register(t0);
Texture2D mask0 : register(t1);
Texture2D mask1 : register(t2);
Texture2D mask2 : register(t3);
SamplerState trilinear_clamp : register(s0);
SamplerState linear_clamp : register(s1);
SamplerState nearest_clamp : register(s2);

static const uint BASE = 1, MASK0 = 2, MASK1 = 4, MASK2 = 8, GLYPH_COVERAGE = 16;
static const uint MASK0_OPAQUE_LUMA = 32, MASK1_OPAQUE_LUMA = 64, MASK2_OPAQUE_LUMA = 128;
static const uint FLAG_CIRCLE_CLIP = 0x100;
static const uint FLAG_COOLDOWN_SWIPE = 0x200;
static const uint FLAG_MASK_LUMINANCE = 0x800;
static const uint FLAG_COOLDOWN_REVERSE = 0x1000;
static const uint FLAG_MASK1_LUMINANCE = 0x2000;
static const uint FLAG_SNAP_PIXEL_GRID = 0x4000;
static const uint DISABLE = 0, ALPHA_KEY = 2, ADD = 3, MOD = 4, MOD2X = 5;
static const uint WRAP_CLAMP = 0, WRAP_REPEAT = 1, WRAP_CLAMP_BLACK = 2, WRAP_CLAMP_BLACK_ADD = 3, WRAP_CLAMP_WHITE = 4, WRAP_MIRROR = 5;
static const uint FILTER_TRILINEAR = 0, FILTER_LINEAR = 1, FILTER_NEAREST = 2;
// Verified from Wow.exe shaders/pixel/dx_5_0/ui.bls (FDID 2977270): Rec.601 luma weights.
static const float3 REC601 = float3(0.299, 0.587, 0.114);

struct Vertex {
    float2 xy : POSITION;
    float2 uv : TEXCOORD0;
    float4 tint : COLOR;
    float2 local : TEXCOORD1;
    float2 mask_uv0 : TEXCOORD2;
    float2 mask_uv1 : TEXCOORD3;
    float2 mask_uv2 : TEXCOORD4;
    float4 uv_rect : TEXCOORD5;
    uint flags : FLAGS;
    float desaturation : TEXCOORD6;
    float progress : TEXCOORD7;
    float snap_bias : TEXCOORD8;
};

struct Pixel {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
    float4 tint : COLOR;
    float2 local : TEXCOORD1;
    float2 mask_uv0 : TEXCOORD2;
    float2 mask_uv1 : TEXCOORD3;
    float2 mask_uv2 : TEXCOORD4;
    nointerpolation float4 uv_rect : TEXCOORD5;
    nointerpolation uint flags : FLAGS;
    float desaturation : TEXCOORD6;
    float progress : TEXCOORD7;
    nointerpolation float snap_bias : TEXCOORD8;
};

Pixel vs_main(Vertex v) {
    Pixel o;
    // Verified from Wow.exe shaders/vertex/dx_5_0/ui.bls (FDID 2977861): snap to integer pixel grid.
    float2 xy = (v.flags & FLAG_SNAP_PIXEL_GRID) ? round(v.xy) : v.xy;
    o.position = float4(xy / viewport * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = v.uv;
    o.tint = v.tint;
    o.local = v.local;
    o.mask_uv0 = v.mask_uv0;
    o.mask_uv1 = v.mask_uv1;
    o.mask_uv2 = v.mask_uv2;
    o.uv_rect = v.uv_rect;
    o.flags = v.flags;
    o.desaturation = v.desaturation;
    o.progress = v.progress;
    o.snap_bias = v.snap_bias;
    return o;
}

// Exact 6-mode coordinate wrap matching Wow.exe ps_ui.bls lines 285-329.
// Returns border status in out_border: 0 = sampled, 1 = CLAMPTOBLACK, 2 = CLAMPTOBLACKADDITIVE, 3 = CLAMPTOWHITE.
float wrap_axis(float coord, uint mode, out uint out_border) {
    out_border = 0;
    if (mode == WRAP_REPEAT) {
        return frac(coord);
    }
    if (mode == WRAP_MIRROR) {
        return abs(frac(coord * 0.5 + 0.5) * 2.0 - 1.0);
    }
    if (coord < 0.0 || coord > 1.0) {
        if (mode == WRAP_CLAMP_BLACK) {
            out_border = 1;
        } else if (mode == WRAP_CLAMP_BLACK_ADD) {
            out_border = 2;
        } else if (mode == WRAP_CLAMP_WHITE) {
            out_border = 3;
        }
    }
    return saturate(coord);
}

float4 border_color(uint border) {
    if (border == 1) return float4(0.0, 0.0, 0.0, 1.0);
    if (border == 2) return float4(0.0, 0.0, 0.0, 0.0);
    return float4(1.0, 1.0, 1.0, 1.0);
}

float sample_mask(Texture2D tex, float2 uv, uint wrap_u, uint wrap_v, bool luminance) {
    uint bu, bv;
    float2 wuv = float2(wrap_axis(uv.x, wrap_u, bu), wrap_axis(uv.y, wrap_v, bv));
    uint border = max(bu, bv);
    float4 m = (border != 0) ? border_color(border) : tex.Sample(linear_clamp, wuv);
    return luminance ? min(m.a, dot(m.rgb, REC601)) : m.a;
}

float4 sample_mip(float2 uv, float4 bounds, uint level) {
    uint width, height, levels;
    base_texture.GetDimensions(level, width, height, levels);
    float2 inset = min(0.5 / float2(width, height), 0.5 * (bounds.zw - bounds.xy));
    float2 clamped = clamp(uv, bounds.xy + inset, bounds.zw - inset);
    if (filter_mode == FILTER_NEAREST) {
        return base_texture.SampleLevel(nearest_clamp, clamped, level);
    }
    if (filter_mode == FILTER_LINEAR) {
        return base_texture.SampleLevel(linear_clamp, clamped, level);
    }
    return base_texture.SampleLevel(trilinear_clamp, clamped, level);
}

float4 sample_base(Pixel p) {
    uint width, height, levels;
    base_texture.GetDimensions(0, width, height, levels);
    float2 span = p.uv_rect.zw - p.uv_rect.xy;
    uint wrap_u = base_wrap & 0xFu;
    uint wrap_v = (base_wrap >> 4) & 0xFu;
    uint bu, bv;
    float2 tile = float2(wrap_axis(p.uv.x, wrap_u, bu), wrap_axis(p.uv.y, wrap_v, bv));
    uint border = max(bu, bv);
    if (border != 0) {
        return border_color(border);
    }
    float2 uv = p.uv_rect.xy + tile * span;
    if (resources & GLYPH_COVERAGE) {
        // Verified from Wow.exe shaders/pixel/dx_5_0/font.bls (FDID 2977135): direct linear coverage into UNORM RT.
        float2 size = float2(width, height);
        int2 pixel = clamp(floor(uv * size), round(p.uv_rect.xy * size), round(p.uv_rect.zw * size) - 1);
        float c = base_texture.Load(int3(pixel, 0)).r;
        return float4(1, 1, 1, c);
    }
    // Compute derivatives before wrapping so tile seams do not select a coarser mip.
    float2 texels = span * float2(width, height);
    float rho = max(length(ddx(p.uv) * texels), length(ddy(p.uv) * texels));
    float lod = clamp(log2(max(rho, 1.0)), 0, levels - 1);
    uint level = (filter_mode == FILTER_LINEAR) ? (uint)round(lod) : (uint)lod;
    level = min(level, levels - 1);
    if (level == 0 && frac(lod) == 0.0 && (p.flags & FLAG_SNAP_PIXEL_GRID) && filter_mode != FILTER_NEAREST) {
        // Verified from Wow.exe ui.bls lines 93-107 & CSimpleTexture (0x64390e):
        // per-texture texelSnappingBias in [0, 1] (0 = pure linear, 1 = crisp texel-center snap).
        float bias = saturate(p.snap_bias);
        if (bias > 0.0) {
            float k = 0.5 / max(1.0 - bias, 1e-3);
            float2 size = float2(width, height);
            float2 tc = uv * size;
            float2 f = frac(tc);
            float2 t = clamp(f * k, 0.0, 0.5)
                + clamp((f - 1.0) * k + 0.5, 0.0, 0.5);
            uv = (floor(tc) + t) / size;
        }
    }
    float4 low = sample_mip(uv, p.uv_rect, level);
    if (filter_mode == FILTER_TRILINEAR && frac(lod) > 0 && level + 1 < levels) {
        low = lerp(low, sample_mip(uv, p.uv_rect, level + 1), frac(lod));
    }
    return low;
}

float4 ps_main(Pixel p) : SV_TARGET {
    float4 texel = (resources & BASE) ? sample_base(p) : float4(1, 1, 1, 1);
    // Verified from Wow.exe ui.bls lines 109-116:
    // UNORM display-space shading; desaturation applies to texture RGB before vertex tint.
    float3 rgb;
    if (resources & BASE) {
        float luma = dot(texel.rgb, REC601);
        float3 base_rgb = lerp(texel.rgb, luma.xxx, saturate(p.desaturation));
        rgb = saturate(base_rgb * p.tint.rgb);
    } else {
        float3 base_rgb = saturate(p.tint.rgb);
        float luma = dot(base_rgb, REC601);
        rgb = lerp(base_rgb, luma.xxx, saturate(p.desaturation));
    }

    float cov = 1.0;
    float2 centered = p.local * 2.0 - 1.0;
    if (p.flags & FLAG_CIRCLE_CLIP) {
        cov *= 1.0 - smoothstep(0.96, 1.0, length(centered));
    }
    if (p.flags & FLAG_COOLDOWN_SWIPE) {
        float dx = (p.flags & FLAG_COOLDOWN_REVERSE) ? -centered.x : centered.x;
        float angle = frac(atan2(dx, -centered.y) / 6.2831853 + 1.0);
        float prog = saturate(p.progress);
        if (angle < prog) discard;
        if (prog > 0.0 && prog < 1.0) {
            // Verified from Wow.exe ps_ui.bls: smooth anti-aliased radial swipe edge.
            float radius = max(length(centered), 1e-4);
            float aa = clamp(length(fwidth(centered)) / (6.2831853 * radius), 1e-4, 0.012);
            cov *= smoothstep(prog, prog + aa, angle);
        }
    }
    if (resources & MASK0) {
        bool lum = ((p.flags & FLAG_MASK_LUMINANCE) != 0) || ((resources & MASK0_OPAQUE_LUMA) != 0);
        cov *= sample_mask(mask0, p.mask_uv0, mask_wrap & 0xFu, (mask_wrap >> 4) & 0xFu, lum);
    }
    if (resources & MASK1) {
        bool lum = ((p.flags & FLAG_MASK1_LUMINANCE) != 0) || ((resources & MASK1_OPAQUE_LUMA) != 0);
        cov *= sample_mask(mask1, p.mask_uv1, (mask_wrap >> 8) & 0xFu, (mask_wrap >> 12) & 0xFu, lum);
    }
    if (resources & MASK2) {
        bool lum = (resources & MASK2_OPAQUE_LUMA) != 0;
        cov *= sample_mask(mask2, p.mask_uv2, (mask_wrap >> 16) & 0xFu, (mask_wrap >> 20) & 0xFu, lum);
    }
    if (blend_mode == MOD || blend_mode == MOD2X) {
        float neutral = blend_mode == MOD ? 1.0 : 0.5;
        return float4(lerp(neutral, rgb, cov), lerp(1.0, saturate(texel.a * p.tint.a), cov));
    }
    float alpha = saturate(texel.a * p.tint.a * cov);
    if (blend_mode == ALPHA_KEY) {
        // Verified from Wow.exe shaders/pixel/dx_5_0/ui_alphatest.bls (FDID 2977271): 128/255 = 0.501961.
        clip(alpha - (128.0 / 255.0));
        return float4(rgb, 1.0);
    }
    // Straight RGBA paired with hardware SRC_ALPHA / INV_SRC_ALPHA (or SRC_ALPHA / ONE for ADD).
    return float4(rgb, alpha);
}

struct PostPixel {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
};

PostPixel vs_post(uint vid : SV_VertexID) {
    PostPixel o;
    float2 uv = float2((vid << 1) & 2, vid & 2);
    o.uv = uv;
    o.position = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float4 ps_post(PostPixel p) : SV_TARGET {
    float4 src = base_texture.Sample(nearest_clamp, p.uv);
    // Verified from Wow.exe shaders/pixel/dx_5_0/ffxcolorcorrection.bls (FDID 2977109, PERM 7):
    // Contrast -> Brightness -> Gamma in display UNORM space.
    float3 rgb = saturate((src.rgb - 0.5) * contrast + brightness + 0.5);
    rgb = pow(max(rgb, 0.0), gamma);
    if (colorblind_mode == 1) {
        float3 sim = float3(
            dot(rgb, float3(0.56667, 0.43333, 0.0)),
            dot(rgb, float3(0.55833, 0.44167, 0.0)),
            dot(rgb, float3(0.0, 0.24167, 0.75833))
        );
        rgb = lerp(rgb, saturate(sim), saturate(colorblind_strength));
    } else if (colorblind_mode == 2) {
        float3 sim = float3(
            dot(rgb, float3(0.625, 0.375, 0.0)),
            dot(rgb, float3(0.70, 0.30, 0.0)),
            dot(rgb, float3(0.0, 0.30, 0.70))
        );
        rgb = lerp(rgb, saturate(sim), saturate(colorblind_strength));
    } else if (colorblind_mode == 3) {
        float3 sim = float3(
            dot(rgb, float3(0.95, 0.05, 0.0)),
            dot(rgb, float3(0.0, 0.43333, 0.56667)),
            dot(rgb, float3(0.0, 0.475, 0.525))
        );
        rgb = lerp(rgb, saturate(sim), saturate(colorblind_strength));
    }
    return float4(saturate(rgb), src.a);
}
