// One pipeline for every primitive: rounded boxes are signed-distance shapes, images sample the
// premultiplied atlas, and masks tint the atlas's alpha. Output is premultiplied alpha.

struct Globals {
    viewport: vec2<f32>,
    srgb_target: f32,
    _padding: f32,
}

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct Instance {
    // x, y, width, height in physical pixels.
    @location(0) bounds: vec4<f32>,
    // left, top, right, bottom in physical pixels.
    @location(1) clip: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    // left, top, right, bottom in atlas texture coordinates.
    @location(4) uv: vec4<f32>,
    // corner radius, border width, kind (0 box, 1 image, 2 mask), unused.
    @location(5) params: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) size: vec2<f32>,
    @location(3) @interpolate(flat) clip: vec4<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
    @location(5) @interpolate(flat) border_color: vec4<f32>,
    @location(6) @interpolate(flat) params: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, instance: Instance) -> Varyings {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    let pixel = instance.bounds.xy + corner * instance.bounds.zw;
    var out: Varyings;
    out.position = vec4<f32>(
        pixel.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - pixel.y / globals.viewport.y * 2.0,
        0.0,
        1.0,
    );
    out.local = corner * instance.bounds.zw;
    out.uv = mix(instance.uv.xy, instance.uv.zw, corner);
    out.size = instance.bounds.zw;
    out.clip = instance.clip;
    out.color = instance.color;
    out.border_color = instance.border_color;
    out.params = instance.params;
    return out;
}

fn rounded_box(point: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(point) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn premultiply(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(color.rgb * color.a, color.a);
}

fn to_linear(color: vec3<f32>) -> vec3<f32> {
    let low = color / 12.92;
    let high = pow((color + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, color <= vec3<f32>(0.04045));
}

// Colors are blended as sRGB values; an sRGB target re-encodes them, so decode first.
fn encode(color: vec4<f32>) -> vec4<f32> {
    if globals.srgb_target < 0.5 || color.a <= 0.0 {
        return color;
    }
    return vec4<f32>(to_linear(color.rgb / color.a) * color.a, color.a);
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let pixel = in.position.xy;
    if pixel.x < in.clip.x || pixel.y < in.clip.y || pixel.x >= in.clip.z || pixel.y >= in.clip.w {
        discard;
    }
    let kind = in.params.z;
    let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
    if kind > 1.5 {
        return encode(premultiply(in.color) * texel.a);
    }
    if kind > 0.5 {
        return encode(texel * in.color.a);
    }
    let half_size = in.size * 0.5;
    let point = in.local - half_size;
    let radius = min(in.params.x, min(half_size.x, half_size.y));
    let outer = clamp(0.5 - rounded_box(point, half_size, radius), 0.0, 1.0);
    let fill = premultiply(in.color) * outer;
    let border_width = in.params.y;
    if border_width <= 0.0 {
        return encode(fill);
    }
    let inner_half = half_size - vec2<f32>(border_width);
    var inner = 0.0;
    if inner_half.x > 0.0 && inner_half.y > 0.0 {
        inner = clamp(
            0.5 - rounded_box(point, inner_half, max(radius - border_width, 0.0)),
            0.0,
            1.0,
        );
    }
    let border = premultiply(in.border_color) * max(outer - inner, 0.0);
    return encode(border + fill * (1.0 - border.a));
}
