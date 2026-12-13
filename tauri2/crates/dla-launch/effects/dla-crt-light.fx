// Old TV screen. Written for DLA Launcher: an old tube screen that costs
// little. One sample for each screen pixel: the picture bent a little, a
// bright line for every game row, and red, green and blue stripes. The lit
// part is brightened by what the lines take.
#include "dla-common.fxh"

#ifndef DLA_CRT_CURVE
#define DLA_CRT_CURVE 1.0
#endif

float4 CrtLightPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float rows = DlaOutputSize.y / DlaSourceSize.y;

    // A bent picture moves its rows against the screen's. With few screen
    // rows for each game row that shows as broad bands, so the bend comes in
    // only as the rows grow.
    float curve = DLA_CRT_CURVE * saturate((rows - 2.0) * 0.5);
    float2 pos = texcoord * 2.0 - 1.0;
    pos *= float2(1.0 + pos.y * pos.y * 0.031 * curve, 1.0 + pos.x * pos.x * 0.041 * curve);
    pos = pos * 0.5 + 0.5;
    if (pos.x < 0.0 || pos.x > 1.0 || pos.y < 0.0 || pos.y > 1.0)
        return float4(0.0, 0.0, 0.0, 1.0);

    float gameRow = floor(pos.y * DlaSourceSize.y);
    float3 color = tex2D(DlaSourceLinear, float2(pos.x, (gameRow + 0.5) / DlaSourceSize.y)).rgb;

    float stripe = floor(position.x) - 3.0 * floor(floor(position.x) / 3.0);
    float3 mask = float3(stripe < 0.5 ? 1.16 : 0.92, (stripe > 0.5 && stripe < 1.5) ? 1.16 : 0.92, stripe > 1.5 ? 1.16 : 0.92);
    if (rows < 1.5)
        return float4(color * mask, 1.0);

    // With two screen rows for a game row the beam sits on the first, so the
    // second is the dark line; in the middle both rows would be alike.
    float fromBeam = pos.y * DlaSourceSize.y - gameRow - (rows < 2.5 ? 0.25 : 0.5);

    // The beam's light follows a cosine across the row: its sum over the
    // screen rows of a game row is then the same wherever the bent row falls
    // on them, which a sharper beam would show as broad bands.
    float depth = min(0.15 + 0.5 * DlaStrength, 0.95);
    float light = 1.0 - depth * (0.5 - 0.5 * cos(6.2831853 * fromBeam));
    float beam = pow(light, 1.0 / 2.2);
    return float4(DlaLift(color, 1.0 - 0.5 * depth) * beam * mask, 1.0);
}

technique DlaCrtLight
{
    pass { VertexShader = DlaVS; PixelShader = CrtLightPS; }
}
