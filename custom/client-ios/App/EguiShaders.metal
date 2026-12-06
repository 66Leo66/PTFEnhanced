#include <metal_stdlib>
using namespace metal;

struct EguiVertexIn {
    float2 pos [[attribute(0)]];
    float2 uv [[attribute(1)]];
    float4 color [[attribute(2)]];
};

struct EguiVertexOut {
    float4 position [[position]];
    float2 uv;
    float4 color;
};

vertex EguiVertexOut egui_vertex(
    EguiVertexIn in [[stage_in]],
    constant float2 &screenSize [[buffer(1)]]
) {
    EguiVertexOut out;
    float2 ndc = float2(
        2.0 * in.pos.x / screenSize.x - 1.0,
        1.0 - 2.0 * in.pos.y / screenSize.y
    );
    out.position = float4(ndc, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

fragment float4 egui_fragment(
    EguiVertexOut in [[stage_in]],
    texture2d<float> tex [[texture(0)]],
    sampler samp [[sampler(0)]]
) {
    return in.color * tex.sample(samp, in.uv);
}
