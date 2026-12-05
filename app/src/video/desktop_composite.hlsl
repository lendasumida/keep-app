Texture2D<float4> desktop : register(t0);
Texture2D<float4> pointer_shape : register(t1);

cbuffer Capture : register(b0) {
    int2 desktop_size;
    int rotation;
    int shape_kind;
    int2 pointer_position;
    int2 pointer_size;
};

float4 vertex(uint vertex_id : SV_VertexID) : SV_Position {
    float2 corner = float2((vertex_id << 1) & 2, vertex_id & 2);
    return float4(corner * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 pixel(float4 position : SV_Position) : SV_Target {
    int2 screen = int2(position.xy);
    int2 source = screen;
    // Valores DXGI_MODE_ROTATION_ROTATE90, ROTATE180 e ROTATE270.
    if (rotation == 2) {
        source = int2(screen.y, desktop_size.y - 1 - screen.x);
    } else if (rotation == 3) {
        source = desktop_size - 1 - screen;
    } else if (rotation == 4) {
        source = int2(desktop_size.x - 1 - screen.y, screen.x);
    }
    float3 background = desktop.Load(int3(source, 0)).rgb;
    int2 local = screen - pointer_position;
    if (shape_kind == 0 || any(local < 0) || any(local >= pointer_size)) {
        return float4(background, 1);
    }
    float4 pointer = pointer_shape.Load(int3(local, 0));
    if (shape_kind == 1) {
        return float4(lerp(background, pointer.rgb, pointer.a), 1);
    }
    uint3 rgb = uint3(round(background * 255));
    if (shape_kind == 2) {
        // Cor mascarada: alfa zero substitui o fundo; alfa 255 inverte seus bits.
        uint3 mask = uint3(round(pointer.rgb * 255));
        rgb = pointer.a == 0 ? mask : rgb ^ mask;
    } else {
        // Monocromático: verde guarda a máscara AND, vermelho guarda a XOR.
        uint keep = uint(round(pointer.g * 255));
        uint invert = uint(round(pointer.r * 255));
        rgb = (rgb & keep) ^ invert;
    }
    return float4(float3(rgb) / 255, 1);
}
