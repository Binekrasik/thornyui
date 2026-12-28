// One pipeline for every primitive: rounded boxes are the shapes of shape.rs with optional
// gradients, shadows are an analytic Gaussian blur of a rounded box, glows are light in a rounded
// box that fades out around a point, images sample the RGBA atlas and masks tint the coverage of
// the single-channel atlas. Every primitive can be clipped to a rounded rectangle. Output is
// premultiplied alpha.

struct Globals {
    viewport: vec2<f32>,
    srgb_target: f32,
    _padding: f32,
}

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

const KIND_BOX: f32 = 0.0;
const KIND_IMAGE: f32 = 1.0;
const KIND_MASK: f32 = 2.0;
const KIND_SHADOW: f32 = 3.0;
const KIND_GLOW: f32 = 4.0;

// shape.rs says what these are.
const SMOOTH_REACH: f32 = 1.6;
const SMOOTH_EXPONENT: f32 = 3.0;
const CURVE_SOFTNESS: f32 = 0.5;

struct Instance {
    // x, y, width, height in physical pixels.
    @location(0) bounds: vec4<f32>,
    // left, top, right, bottom in physical pixels.
    @location(1) clip: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    // left, top, right, bottom in atlas texture coordinates.
    @location(4) uv: vec4<f32>,
    // border width, kind, unused, shadow margin.
    @location(5) params: vec4<f32>,
    // corner radii: top left, top right, bottom right, bottom left.
    @location(6) radii: vec4<f32>,
    // the gradient's end color.
    @location(7) end_color: vec4<f32>,
    // gradient direction x and y, whether a gradient applies, whether a shadow is hollow; for a
    // glow the light's position from the box's top left and its radius, in physical pixels.
    @location(8) extra: vec4<f32>,
    // clip corner radii: top left, top right, bottom right, bottom left.
    @location(9) clip_radii: vec4<f32>,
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
    @location(7) @interpolate(flat) radii: vec4<f32>,
    @location(8) @interpolate(flat) end_color: vec4<f32>,
    @location(9) @interpolate(flat) extra: vec4<f32>,
    @location(10) @interpolate(flat) clip_radii: vec4<f32>,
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
    out.radii = instance.radii;
    out.end_color = instance.end_color;
    out.extra = instance.extra;
    out.clip_radii = instance.clip_radii;
    return out;
}

// The radius of the corner in the quadrant of `point`, relative to the box center.
fn corner_radius(point: vec2<f32>, radii: vec4<f32>) -> f32 {
    if point.x < 0.0 {
        return select(radii.w, radii.x, point.y < 0.0);
    }
    return select(radii.z, radii.y, point.y < 0.0);
}

// Where the pixel at `point`, from the center of a box of `half_size` with `radii`, lies on its
// edge: the distance to it, negative inside, the absolute components of its normal, the larger one
// first, and how sharp it is. RoundedBox in shape.rs explains the corners' curve.
fn edge(point: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> vec4<f32> {
    let limit = max(min(half_size.x, half_size.y), 0.0);
    let radius = clamp(corner_radius(point, radii), 0.0, limit);
    let reach = min(radius * SMOOTH_REACH, limit);
    let q = abs(point) - half_size + vec2<f32>(reach);
    let longer = max(q.x, q.y);
    let shorter = min(q.x, q.y);
    if shorter <= 0.0 {
        return vec4<f32>(longer - reach, 1.0, 0.0, 0.0);
    }
    var smoothing = 0.0;
    if radius > 0.0 {
        smoothing = (reach / radius - 1.0) / (SMOOTH_REACH - 1.0);
    }
    let exponent = mix(2.0, SMOOTH_EXPONENT, smoothing);
    let t = shorter / longer;
    let slope = pow(t, exponent - 1.0);
    let sum = 1.0 + slope * t;
    let steepness = sqrt(1.0 + slope * slope);
    let gradient = steepness / pow(sum, 1.0 - 1.0 / exponent);
    let from_center = longer * pow(sum, 1.0 / exponent);
    let near = min(from_center / max(reach, 0.001), 1.0);
    return vec4<f32>(
        (from_center - reach) / mix(1.0, gradient, near),
        1.0 / steepness,
        slope / steepness,
        smoothing,
    );
}

// How much of a pixel counts as on the inner side of `edge` moved `inward`: the area of a unit
// square cut by a straight line, or less of a fade the sharper the edge is.
fn covered(edge: vec4<f32>, inward: f32) -> f32 {
    let distance = edge.x + inward;
    let away = abs(distance);
    let reach = (edge.y + edge.z) * 0.5;
    var outside = 0.0;
    if away < reach {
        let left = reach - away;
        if away <= (edge.y - edge.z) * 0.5 {
            outside = 0.5 - away / edge.y;
        } else {
            outside = left * left / (2.0 * edge.y * edge.z);
        }
    }
    let area = select(1.0 - outside, outside, distance > 0.0);
    let sharp = clamp(0.5 - distance / CURVE_SOFTNESS, 0.0, 1.0);
    return mix(area, sharp, edge.w);
}

// `edge` as an outline's, which is equally sharp along every curve.
fn outlined(edge: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(edge.xyz, select(0.0, 1.0, edge.z > 0.0));
}

// How much of the pixel at `point` a box of `half_size` with `radii` covers.
fn coverage(point: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    return covered(edge(point, half_size, radii), 0.0);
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

fn gaussian(x: f32, sigma: f32) -> f32 {
    return exp(-(x * x) / (2.0 * sigma * sigma)) / (2.5066283 * sigma);
}

fn erf2(value: vec2<f32>) -> vec2<f32> {
    let s = sign(value);
    let a = abs(value);
    var x = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    x = x * x;
    return s - s / (x * x);
}

// The blurred coverage along x of the row `y` of a rounded box, relative to its center.
fn shadow_row(x: f32, y: f32, sigma: f32, radius: f32, half_size: vec2<f32>) -> f32 {
    let delta = min(half_size.y - radius - abs(y), 0.0);
    let curved = half_size.x - radius + sqrt(max(0.0, radius * radius - delta * delta));
    let integral = 0.5 + 0.5 * erf2((x + vec2<f32>(-curved, curved)) * (0.70710678 / sigma));
    return integral.y - integral.x;
}

// A rounded box of `half_size` blurred by a Gaussian of `sigma`, at `point` from its center:
// exact across x, sampled four times across y.
fn shadow(point: vec2<f32>, half_size: vec2<f32>, radius: f32, sigma: f32) -> f32 {
    let low = point.y - half_size.y;
    let high = point.y + half_size.y;
    let start = clamp(-3.0 * sigma, low, high);
    let end = clamp(3.0 * sigma, low, high);
    let step = (end - start) / 4.0;
    var y = start + step * 0.5;
    var value = 0.0;
    for (var i = 0; i < 4; i++) {
        value += shadow_row(point.x, point.y - y, sigma, radius, half_size) * gaussian(y, sigma) * step;
        y += step;
    }
    return value;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let pixel = in.position.xy;
    if pixel.x < in.clip.x || pixel.y < in.clip.y || pixel.x >= in.clip.z || pixel.y >= in.clip.w {
        discard;
    }
    var clipped = 1.0;
    if max(max(in.clip_radii.x, in.clip_radii.y), max(in.clip_radii.z, in.clip_radii.w)) > 0.0 {
        let clip_half = (in.clip.zw - in.clip.xy) * 0.5;
        let clip_point = pixel - (in.clip.xy + clip_half);
        clipped = coverage(clip_point, clip_half, in.clip_radii);
    }
    let kind = in.params.y;
    // Boxes, shadows and glows sample nothing.
    if kind > KIND_GLOW - 0.5 {
        let half_size = in.size * 0.5;
        let point = in.local - half_size;
        var at = edge(point, half_size, in.radii);
        if in.params.x > 0.0 {
            at = outlined(at);
        }
        var lit = covered(at, 0.0);
        if in.params.x > 0.0 {
            lit -= covered(at, in.params.x);
        }
        let offset = (in.local - in.extra.xy) / in.extra.z;
        let level = max(1.0 - dot(offset, offset), 0.0);
        return encode(premultiply(in.color) * (level * level * lit * clipped));
    }
    if kind > KIND_SHADOW - 0.5 {
        let margin = in.params.w;
        let half_size = in.size * 0.5 - vec2<f32>(margin);
        let point = in.local - in.size * 0.5;
        let radius = min(in.radii.x, min(half_size.x, half_size.y));
        var strength = shadow(point, half_size, radius, max(margin / 3.0, 0.001));
        if in.extra.w > 0.5 {
            strength *= 1.0 - coverage(point, half_size, vec4<f32>(radius));
        }
        return encode(premultiply(in.color) * strength * clipped);
    }
    if kind > KIND_MASK - 0.5 {
        let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
        return encode(premultiply(in.color) * texel.r * clipped);
    }
    if kind > KIND_IMAGE - 0.5 {
        let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
        return encode(texel * in.color.a * clipped);
    }
    let half_size = in.size * 0.5;
    let point = in.local - half_size;
    let border_width = in.params.x;
    // Plain rectangles, most of what a frame draws, skip the rounded-box distance.
    let square = max(max(in.radii.x, in.radii.y), max(in.radii.z, in.radii.w)) <= 0.0;
    if square && border_width <= 0.0 && in.extra.z < 0.5 {
        let edges = clamp(half_size - abs(point) + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
        return encode(premultiply(in.color) * (edges.x * edges.y * clipped));
    }
    var at = edge(point, half_size, in.radii);
    if border_width > 0.0 {
        at = outlined(at);
    }
    let outer = covered(at, 0.0);
    var fill_color = premultiply(in.color);
    if in.extra.z > 0.5 {
        let direction = in.extra.xy;
        let reach = abs(direction.x) * half_size.x + abs(direction.y) * half_size.y;
        let t = clamp(dot(point, direction) / max(reach, 0.001) * 0.5 + 0.5, 0.0, 1.0);
        fill_color = mix(fill_color, premultiply(in.end_color), t);
    }
    if border_width <= 0.0 {
        return encode(fill_color * (outer * clipped));
    }
    // The border lies over the fill in its own part of the pixel alone, so the fill doesn't
    // thicken the curve where both only reach into it.
    let line = max(outer - covered(at, border_width), 0.0);
    let border = premultiply(in.border_color) * line;
    return encode((border + fill_color * max(outer - border.a, 0.0)) * clipped);
}
