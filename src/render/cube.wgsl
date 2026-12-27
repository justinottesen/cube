struct Uniforms {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> uniforms: Uniforms;

struct Fragment {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
) -> Fragment {
    var out: Fragment;
    out.clip = uniforms.view_projection * uniforms.model * vec4<f32>(position, 1.0);
    out.normal = (uniforms.model * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: Fragment) -> @location(0) vec4<f32> {
    let plastic = vec3<f32>(0.0035, 0.0035, 0.0042);

    // The sticker is a rounded square inset from the edges of the cubie face.
    // `distance` is negative inside it and positive outside.
    let extent = 0.87;
    let radius = 0.20;
    let corner = abs(in.uv) - vec2<f32>(extent - radius);
    let distance = length(max(corner, vec2<f32>(0.0))) + min(max(corner.x, corner.y), 0.0) - radius;
    let blur = fwidth(distance);
    let sticker = (1.0 - smoothstep(-blur, blur, distance)) * in.color.a;

    // One fixed light above, in front and to the right, over plenty of
    // ambient light: enough shading to read the shape without dulling colours.
    let light = normalize(vec3<f32>(0.35, 0.80, 0.50));
    let shade = 0.60 + 0.40 * max(dot(normalize(in.normal), light), 0.0);
    return vec4<f32>(encode_srgb(mix(plastic, in.color.rgb, sticker) * shade), 1.0);
}

// The image is stored sRGB-encoded (see COLOR_FORMAT), so encode by hand.
fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}
