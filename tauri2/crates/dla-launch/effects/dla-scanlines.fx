// Scanlines. Written for DLA Launcher: a dark gap between the rows of the
// game's picture, with the lit rows brightened by what the gaps take. At the
// game's own size, where a row is one pixel, every second row goes dark.
#include "dla-common.fxh"

float4 ScanlinesPS(float4 position : SV_Position, float2 texcoord : TEXCOORD) : SV_Target
{
    float3 color = tex2D(DlaSourcePoint, texcoord).rgb;
    int row = int(position.y);
    int outputRows = BUFFER_HEIGHT;
    int gameRows = GAMESCOPE_SOURCE_HEIGHT;
    float rows = DlaOutputSize.y / DlaSourceSize.y;
    bool dark;
    float share;
    if (rows < 1.5)
    {
        dark = row - 2 * (row / 2) == 1;
        share = 0.5;
    }
    else
    {
        // The last screen rows of every game row go dark: about one in three.
        // Whole numbers, so that every game row gets the same gap where the
        // enlargement is not a whole number and rows differ in height.
        int gap = max(1, (34 * outputRows + 50 * gameRows) / (100 * gameRows));
        int gameRow = (2 * row + 1) * gameRows / (2 * outputRows);
        int nextStarts = (2 * (gameRow + 1) * outputRows + gameRows - 1) / (2 * gameRows);
        dark = row >= nextStarts - gap;
        share = gap / rows;
    }
    float depth = min(0.6 * DlaStrength, 0.95);
    float kept = 1.0 - share + share * pow(1.0 - depth, 2.2);
    return float4(DlaLift(color, kept) * (dark ? 1.0 - depth : 1.0), 1.0);
}

technique DlaScanlines
{
    pass { VertexShader = DlaVS; PixelShader = ScanlinesPS; }
}
