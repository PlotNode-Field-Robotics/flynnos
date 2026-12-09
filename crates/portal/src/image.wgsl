// PORTAL image quads: a page or picture drawn at full pixel density over
// the half-block cells that stand in for it (FT-79). One quad per image;
// the texture is the image's RGBA pixels, sampled linearly.

struct Globals {
    screen: vec2<f32>,
    atlas: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Inst {
    @location(0) rect: vec4<f32>, // x, y, w, h in pixels
    @location(1) uv: vec4<f32>,   // u0, v0, u1, v1 (0..1)
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, q: Inst) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let p = q.rect.xy + c * q.rect.zw;
    var out: VsOut;
    out.pos = vec4<f32>(p.x / g.screen.x * 2.0 - 1.0, 1.0 - p.y / g.screen.y * 2.0, 0.0, 1.0);
    out.uv = mix(q.uv.xy, q.uv.zw, c);
    return out;
}

@fragment
fn fs(i: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(tex, samp, i.uv, 0.0);
}
