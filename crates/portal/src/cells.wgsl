// PORTAL cell renderer: one instanced quad per background, line, glyph or
// glow. kind 0 = solid colour, 1 = glyph (alpha from the atlas), 2 = glow
// (a soft halo around the quad's inner box, drawn with additive blending).

struct Globals {
    screen: vec2<f32>,
    atlas: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas_tex: texture_2d<f32>;
@group(0) @binding(2) var atlas_samp: sampler;

struct Quad {
    @location(0) rect: vec4<f32>,   // x, y, w, h in pixels
    @location(1) uv: vec4<f32>,     // atlas pixels: x0, y0, x1, y1
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>, // kind, glow radius, -, -
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
    @location(3) size: vec2<f32>,
    @location(4) params: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, q: Quad) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let p = q.rect.xy + c * q.rect.zw;
    var out: VsOut;
    out.pos = vec4<f32>(p.x / g.screen.x * 2.0 - 1.0, 1.0 - p.y / g.screen.y * 2.0, 0.0, 1.0);
    out.uv = mix(q.uv.xy, q.uv.zw, c) / g.atlas;
    out.color = q.color;
    out.local = c * q.rect.zw;
    out.size = q.rect.zw;
    out.params = q.params;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let kind = u32(in.params.x + 0.5);
    if kind == 1u {
        let a = textureSampleLevel(atlas_tex, atlas_samp, in.uv, 0.0).r;
        return vec4<f32>(in.color.rgb, in.color.a * a);
    }
    if kind == 2u {
        let r = in.params.y;
        let half_inner = max(in.size * 0.5 - vec2<f32>(r, r), vec2<f32>(0.0, 0.0));
        let d = length(max(abs(in.local - in.size * 0.5) - half_inner, vec2<f32>(0.0, 0.0)));
        let f = 1.0 - smoothstep(0.0, r, d);
        return vec4<f32>(in.color.rgb, in.color.a * f * f);
    }
    return in.color;
}
