// Shared by the Picture looks of DLA Launcher (the dla-*.fx effects), which
// its own build of gamescope draws. Written for DLA Launcher.
//
// With gamescope's GAMESCOPE_RESHADE_OUTPUT_SIZE the effect reads the game's
// picture at its own size (GAMESCOPE_SOURCE_*) and writes at the size the
// picture has on the screen (BUFFER_*). Without it both sizes are the game's.
#pragma once

#ifndef GAMESCOPE_SOURCE_WIDTH
#define GAMESCOPE_SOURCE_WIDTH BUFFER_WIDTH
#define GAMESCOPE_SOURCE_HEIGHT BUFFER_HEIGHT
#endif

// 0.5 is Soft, 1.0 Medium and 1.5 Strong. The launcher passes the player's
// choice through GAMESCOPE_RESHADE_DEFINES.
#ifndef DLA_STRENGTH
#define DLA_STRENGTH 1.0
#endif

uniform float DlaStrength = DLA_STRENGTH;

static const float2 DlaSourceSize = float2(GAMESCOPE_SOURCE_WIDTH, GAMESCOPE_SOURCE_HEIGHT);
static const float2 DlaOutputSize = float2(BUFFER_WIDTH, BUFFER_HEIGHT);

texture DlaSourceTex : COLOR;
sampler DlaSourcePoint { Texture = DlaSourceTex; MagFilter = POINT; MinFilter = POINT; MipFilter = POINT; AddressU = CLAMP; AddressV = CLAMP; };
sampler DlaSourceLinear { Texture = DlaSourceTex; AddressU = CLAMP; AddressV = CLAMP; };

void DlaVS(in uint id : SV_VertexID, out float4 position : SV_Position, out float2 texcoord : TEXCOORD)
{
    texcoord.x = (id == 2) ? 2.0 : 0.0;
    texcoord.y = (id == 1) ? 2.0 : 0.0;
    position = float4(texcoord * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

// Dark lines take light from the picture. This gives it back to what stays
// lit: `kept` is the share of light the lines leave, counted as the eye sums
// it (pixel values are gamma 2.2). A quarter of the gain bends bright colours
// toward white instead of clipping them, so light parts keep some shading.
float3 DlaLift(float3 color, float kept)
{
    float gain = pow(1.0 / kept, 1.0 / 2.2);
    float3 bent = 1.0 - pow(1.0 - saturate(color), float3(gain, gain, gain));
    return lerp(saturate(color * gain), bent, 0.25);
}
