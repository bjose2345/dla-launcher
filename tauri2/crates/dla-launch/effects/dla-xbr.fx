// Rounded pixel art. A port to ReShade FX, made for DLA Launcher, of
// Hyllian's xBR-lv2 Shader (libretro slang-shaders,
// edge-smoothing/xbr/shaders/xbr-lv2-standalone.slang):
//
//   Copyright (C) 2011-2022 Hyllian - sergiogdb@gmail.com
//
//   Permission is hereby granted, free of charge, to any person obtaining a
//   copy of this software and associated documentation files (the
//   "Software"), to deal in the Software without restriction, including
//   without limitation the rights to use, copy, modify, merge, publish,
//   distribute, sublicense, and/or sell copies of the Software, and to permit
//   persons to whom the Software is furnished to do so, subject to the
//   following conditions:
//
//   The above copyright notice and this permission notice shall be included in
//   all copies or substantial portions of the Software.
//
//   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//   IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//   FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
//   THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//   LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
//   FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//   DEALINGS IN THE SOFTWARE.
//
//   Incorporates some of the ideas from SABR shader. Thanks to Joshua Street.
#include "dla-common.fxh"

static const float XBR_EQ_THRESHOLD = 0.32;
static const float XBR_LV2_COEFFICIENT = 0.30;
static const float lv2_cf = XBR_LV2_COEFFICIENT + 2.0;

static const float4 Ao = float4(1.0, -1.0, -1.0, 1.0);
static const float4 Bo = float4(1.0, 1.0, -1.0, -1.0);
static const float4 Co = float4(1.5, 0.5, -0.5, 0.5);
static const float4 Ax = float4(1.0, -1.0, -1.0, 1.0);
static const float4 Bx = float4(0.5, 2.0, -0.5, -2.0);
static const float4 Cx = float4(1.0, 1.0, -0.5, 0.0);
static const float4 Ay = float4(1.0, -1.0, -1.0, 1.0);
static const float4 By = float4(2.0, 0.5, -2.0, -0.5);
static const float4 Cy = float4(2.0, 0.0, -1.0, 0.5);
static const float4 Ci = float4(0.25, 0.25, 0.25, 0.25);

static const float3 v2f = float3(65536.0, 256.0, 1.0);
static const float3 Yw = float3(0.2627, 0.6780, 0.0593);

float4 LTE(float4 A, float4 B) { return step(A, B); }
float4 LT(float4 A, float4 B) { return float4(A.x < B.x ? 1.0 : 0.0, A.y < B.y ? 1.0 : 0.0, A.z < B.z ? 1.0 : 0.0, A.w < B.w ? 1.0 : 0.0); }
float4 NOT(float4 A) { return float4(1.0, 1.0, 1.0, 1.0) - A; }
float4 diff(float4 A, float4 B) { return float4(A.x != B.x ? 1.0 : 0.0, A.y != B.y ? 1.0 : 0.0, A.z != B.z ? 1.0 : 0.0, A.w != B.w ? 1.0 : 0.0); }
float dist(float3 A, float3 B) { return dot(abs(A - B), Yw); }

// Four pixels at a time, one for each rotation of the pattern.
struct Quad { float3 a; float3 b; float3 c; float3 d; };

Quad quad(float3 a, float3 b, float3 c, float3 d)
{
    Quad q;
    q.a = a; q.b = b; q.c = c; q.d = d;
    return q;
}

float4 code(Quad q) { return float4(dot(v2f, q.a), dot(v2f, q.b), dot(v2f, q.c), dot(v2f, q.d)); }
float4 dist4(Quad A, Quad B) { return float4(dist(A.a, B.a), dist(A.b, B.b), dist(A.c, B.c), dist(A.d, B.d)); }
float4 eq(Quad A, Quad B) { return step(dist4(A, B), float4(XBR_EQ_THRESHOLD, XBR_EQ_THRESHOLD, XBR_EQ_THRESHOLD, XBR_EQ_THRESHOLD)); }
float4 neq(Quad A, Quad B) { return float4(1.0, 1.0, 1.0, 1.0) - eq(A, B); }

float4 weighted_distance(Quad a, Quad b, Quad c, Quad d, Quad e, Quad f, Quad g, Quad h)
{
    return dist4(a, b) + dist4(a, c) + dist4(d, e) + dist4(d, f) + 4.0 * dist4(g, h);
}

float3 px(float2 uv) { return tex2Dlod(DlaSourcePoint, float4(uv, 0.0, 0.0)).rgb; }

float4 XbrPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float2 uv = texcoord * 1.0001;
    float aa_factor = 2.0 * DlaSourceSize.x / DlaOutputSize.x;
    float dx = 1.0 / DlaSourceSize.x;
    float dy = 1.0 / DlaSourceSize.y;

    //    A1 B1 C1
    // A0  A  B  C C4
    // D0  D  E  F F4
    // G0  G  H  I I4
    //    G5 H5 I5
    float2 fp = frac(uv * DlaSourceSize);

    float3 A1 = px(uv + float2(-dx, -2.0 * dy));
    float3 B1 = px(uv + float2(0.0, -2.0 * dy));
    float3 C1 = px(uv + float2(dx, -2.0 * dy));
    float3 A = px(uv + float2(-dx, -dy));
    float3 B = px(uv + float2(0.0, -dy));
    float3 C = px(uv + float2(dx, -dy));
    float3 D = px(uv + float2(-dx, 0.0));
    float3 E = px(uv);
    float3 F = px(uv + float2(dx, 0.0));
    float3 G = px(uv + float2(-dx, dy));
    float3 H = px(uv + float2(0.0, dy));
    float3 I = px(uv + float2(dx, dy));
    float3 G5 = px(uv + float2(-dx, 2.0 * dy));
    float3 H5 = px(uv + float2(0.0, 2.0 * dy));
    float3 I5 = px(uv + float2(dx, 2.0 * dy));
    float3 A0 = px(uv + float2(-2.0 * dx, -dy));
    float3 D0 = px(uv + float2(-2.0 * dx, 0.0));
    float3 G0 = px(uv + float2(-2.0 * dx, dy));
    float3 C4 = px(uv + float2(2.0 * dx, -dy));
    float3 F4 = px(uv + float2(2.0 * dx, 0.0));
    float3 I4 = px(uv + float2(2.0 * dx, dy));

    Quad b = quad(B, D, H, F);
    Quad c = quad(C, A, G, I);
    Quad d = quad(D, H, F, B);
    Quad e = quad(E, E, E, E);
    Quad f = quad(F, B, D, H);
    Quad g = quad(G, I, C, A);
    Quad h = quad(H, F, B, D);
    Quad i = quad(I, C, A, G);

    Quad i4 = quad(I4, C1, A0, G5);
    Quad i5 = quad(I5, C4, A1, G0);
    Quad h5 = quad(H5, F4, B1, D0);
    Quad f4 = quad(F4, B1, D0, H5);

    float4 b_ = code(b);
    float4 c_ = code(c);
    float4 d_ = b_.yzwx;
    float4 e_ = code(e);
    float4 f_ = b_.wxyz;
    float4 g_ = c_.zwxy;
    float4 h_ = b_.zwxy;

    float4 fx = Ao * fp.y + Bo * fp.x;
    float4 fx_l = Ax * fp.y + Bx * fp.x;
    float4 fx_u = Ay * fp.y + By * fp.x;

    float4 irlv0 = diff(e_, f_) * diff(e_, h_);
    float4 irlv1 = saturate(irlv0 * (neq(f, b) * neq(f, c) + neq(h, d) * neq(h, g) + eq(e, i) * (neq(f, f4) * neq(f, i4) + neq(h, h5) * neq(h, i5)) + eq(e, g) + eq(e, c)));

    float4 irlv2l = diff(e_, g_) * diff(d_, g_);
    float4 irlv2u = diff(e_, c_) * diff(b_, c_);

    float4 delta = float4(aa_factor, aa_factor, aa_factor, aa_factor);
    float4 deltaL = float4(0.5, 1.0, 0.5, 1.0) * aa_factor;
    float4 deltaU = deltaL.yxwz;

    float4 fx45i = saturate(0.5 + (fx - Co - Ci) / delta);
    float4 fx45 = saturate(0.5 + (fx - Co) / delta);
    float4 fx30 = saturate(0.5 + (fx_l - Cx) / deltaL);
    float4 fx60 = saturate(0.5 + (fx_u - Cy) / deltaU);

    float4 wd1 = weighted_distance(e, c, g, i, h5, f4, h, f);
    float4 wd2 = weighted_distance(h, d, i5, f, i4, b, e, i);

    float4 d_fg = dist4(f, g);
    float4 d_hc = dist4(h, c);

    float4 edri = LTE(wd1, wd2) * irlv0;
    float4 edr = LT(wd1, wd2) * irlv1 * NOT(edri.yzwx * edri.wxyz);
    float4 edr_l = LTE(lv2_cf * d_fg, d_hc) * irlv2l * edr * (NOT(edri.yzwx) * eq(e, c));
    float4 edr_u = LTE(lv2_cf * d_hc, d_fg) * irlv2u * edr * (NOT(edri.wxyz) * eq(e, g));

    fx45i = edri * fx45i;
    fx45 = edr * fx45;
    fx30 = edr_l * fx30;
    fx60 = edr_u * fx60;

    float4 pick = LTE(dist4(e, f), dist4(e, h));
    float4 maximos = max(max(fx30, fx60), max(fx45, fx45i));

    float3 res1 = lerp(E, lerp(H, F, pick.x), maximos.x);
    float3 res2 = lerp(E, lerp(B, D, pick.z), maximos.z);
    float3 res1a = lerp(res1, res2, step(dist(E, res1), dist(E, res2)));

    res1 = lerp(E, lerp(F, B, pick.y), maximos.y);
    res2 = lerp(E, lerp(D, H, pick.w), maximos.w);
    float3 res1b = lerp(res1, res2, step(dist(E, res1), dist(E, res2)));

    float3 res = lerp(res1a, res1b, step(dist(E, res1a), dist(E, res1b)));
    return float4(res, 1.0);
}

technique DlaXbr
{
    pass { VertexShader = DlaVS; PixelShader = XbrPS; }
}
