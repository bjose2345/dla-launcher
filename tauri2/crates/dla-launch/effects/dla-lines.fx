// Drawn art with clearer lines. A port to ReShade FX, made for DLA Launcher,
// of Anime4K v3.2 Deblur DoG (bloc97/Anime4K,
// glsl/Deblur/Anime4K_Deblur_DoG.glsl):
//
// MIT License
//
// Copyright (c) 2019-2021 bloc97
// All rights reserved.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
#include "dla-common.fxh"

static const float BLUR_CURVE = 0.6;
static const float BLUR_THRESHOLD = 0.1;
static const float NOISE_THRESHOLD = 0.001;
static const float2 DlaPixel = float2(1.0 / BUFFER_WIDTH, 1.0 / BUFFER_HEIGHT);

texture DlaLumaTex { Width = BUFFER_WIDTH; Height = BUFFER_HEIGHT; Format = R16F; };
texture DlaKernelXTex { Width = BUFFER_WIDTH; Height = BUFFER_HEIGHT; Format = RGBA16F; };
texture DlaKernelTex { Width = BUFFER_WIDTH; Height = BUFFER_HEIGHT; Format = RGBA16F; };
sampler DlaLuma { Texture = DlaLumaTex; MagFilter = POINT; MinFilter = POINT; AddressU = CLAMP; AddressV = CLAMP; };
sampler DlaKernelX { Texture = DlaKernelXTex; MagFilter = POINT; MinFilter = POINT; AddressU = CLAMP; AddressV = CLAMP; };
sampler DlaKernel { Texture = DlaKernelTex; MagFilter = POINT; MinFilter = POINT; AddressU = CLAMP; AddressV = CLAMP; };

float max3v(float a, float b, float c) { return max(max(a, b), c); }
float min3v(float a, float b, float c) { return min(min(a, b), c); }

float4 LumaPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    return float4(dot(float3(0.299, 0.587, 0.114), tex2D(DlaSourceLinear, texcoord).rgb), 0.0, 0.0, 1.0);
}

float4 KernelXPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float2 d = float2(DlaPixel.x, 0.0);
    float a = tex2D(DlaLuma, texcoord - d).x;
    float b = tex2D(DlaLuma, texcoord).x;
    float c = tex2D(DlaLuma, texcoord + d).x;
    float g = (tex2D(DlaLuma, texcoord - d - d).x + tex2D(DlaLuma, texcoord + d + d).x) * 0.06136;
    g = g + (a + c) * 0.24477;
    g = g + b * 0.38774;
    return float4(g, min3v(a, b, c), max3v(a, b, c), 1.0);
}

float4 KernelYPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float2 d = float2(0.0, DlaPixel.y);
    float3 a = tex2D(DlaKernelX, texcoord - d).xyz;
    float3 b = tex2D(DlaKernelX, texcoord).xyz;
    float3 c = tex2D(DlaKernelX, texcoord + d).xyz;
    float g = (tex2D(DlaKernelX, texcoord - d - d).x + tex2D(DlaKernelX, texcoord + d + d).x) * 0.06136;
    g = g + (a.x + c.x) * 0.24477;
    g = g + b.x * 0.38774;
    return float4(g, min3v(a.y, b.y, c.y), max3v(a.z, b.z, c.z), 1.0);
}

float4 ApplyPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float luma = tex2D(DlaLuma, texcoord).x;
    float3 kernel = tex2D(DlaKernel, texcoord).xyz;
    float c = (luma - kernel.x) * 0.6 * DlaStrength;

    float t_range = BLUR_THRESHOLD - NOISE_THRESHOLD;
    float c_t = abs(c);
    if (c_t > NOISE_THRESHOLD)
    {
        c_t = (c_t - NOISE_THRESHOLD) / t_range;
        c_t = pow(c_t, BLUR_CURVE);
        c_t = c_t * t_range + NOISE_THRESHOLD;
        c_t = c_t * sign(c);
    }
    else
    {
        c_t = c;
    }

    float cc = clamp(c_t + luma, kernel.y, kernel.z) - luma;
    return float4(tex2D(DlaSourceLinear, texcoord).rgb + cc, 1.0);
}

technique DlaLines
{
    pass { VertexShader = DlaVS; PixelShader = LumaPS; RenderTarget = DlaLumaTex; }
    pass { VertexShader = DlaVS; PixelShader = KernelXPS; RenderTarget = DlaKernelXTex; }
    pass { VertexShader = DlaVS; PixelShader = KernelYPS; RenderTarget = DlaKernelTex; }
    pass { VertexShader = DlaVS; PixelShader = ApplyPS; }
}
