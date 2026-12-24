// Live viewport shaders: sky dome + ground (full-screen, writes depth), lit meshes, the sun's
// shadow map, all sharing one atmosphere model. A preview approximation of Bryce's look; the
// faithful renderer comes from the reverse-engineered sky model later.
//
// Depth is reverse-Z (1 = near, 0 = infinitely far) for precision across a whole landscape.

struct Globals {
    view_proj: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    cam_pos: vec4<f32>,
    cam_fwd: vec4<f32>,    // w = tan(fov / 2)
    cam_right: vec4<f32>,  // w = aspect
    cam_up: vec4<f32>,     // w = time
    sun_dir: vec4<f32>,    // w = sun intensity
    sun_color: vec4<f32>,  // disc colour
    halo_color: vec4<f32>,
    horizon: vec4<f32>,    // horizon colour for the current sky mode (computed on the CPU)
    dome: vec4<f32>,       // zenith colour for the current sky mode
    ambient: vec4<f32>,    // w = ambient intensity
    haze: vec4<f32>,       // w = haze amount
    fog: vec4<f32>,        // w = fog amount
    clouds: vec4<f32>,     // x cover, y frequency, z amplitude, w height
    cumulus: vec4<f32>,    // w = shadow intensity
    extra: vec4<f32>,      // x fog height, y show grid, z shadows on
    light: vec4<f32>,      // sun light colour
    stratus: vec4<f32>,    // stratus colour; w = layer bits (1 cumulus, 2 stratus)
    wash: vec4<f32>,       // Sky Dome colour wash; w = 1 in Atmosphere Off mode
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_cmp: sampler_comparison;

struct Object {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    color: vec4<f32>,       // base colour; w = 1 when selected
    ambient: vec4<f32>,     // ambient colour × ambience; w = diffusion
    specular: vec4<f32>,    // specular colour × specularity; w = reflection
    transparent: vec4<f32>, // w = transparency
    extra: vec4<f32>,       // x = use the mesh's colours, y = metallicity
    tex_min: vec4<f32>,     // texture volume corner (object space); w = TEX_* flags
    tex_scale: vec4<f32>,   // 1 / texture volume size; w = ambience
};
@group(1) @binding(0) var<uniform> obj: Object;
// The material's procedural texture, baked over the object's bounds (renderer.rs, textures.rs).
@group(2) @binding(0) var volume: texture_3d<f32>;
@group(2) @binding(1) var volume_sampler: sampler;
const TEX_DIFFUSE: u32 = 1u;
const TEX_AMBIENT: u32 = 2u;
const TEX_TRANSPARENCY: u32 = 4u;

// ---------------------------------------------------------------- shared

fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}
fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2<f32>(1.0, 0.0));
    let c = hash(i + vec2<f32>(0.0, 1.0));
    let d = hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}
fn fbm(p0: vec2<f32>) -> f32 {
    var p = p0;
    var v = 0.0;
    var a = 0.5;
    for (var k = 0; k < 5; k++) {
        v += a * vnoise(p);
        p = p * 2.03 + vec2<f32>(17.0, 9.0);
        a *= 0.5;
    }
    return v;
}

fn has_layer(bit: f32) -> bool {
    return (u32(g.stratus.w) & u32(bit)) != 0u;
}

fn cloud_density(d: vec3<f32>, height: f32, scale: f32, cover: f32, soft: f32) -> f32 {
    let t = height / d.y;
    let p = d.xz * t * scale + vec2<f32>(g.cam_up.w * 0.01, 0.0);
    let n = fbm(p);
    return smoothstep(1.0 - cover, 1.0 - cover + soft, n) * smoothstep(0.0, 0.15, d.y);
}

/// How much haze colour replaces the sky looking `up` (sine of the elevation): grows with the
/// path length through the haze, and with the square of the amount. Fitted to Bryce's preset
/// thumbnails (light haze barely tints; haze above ~2 owns the horizon and tints the zenith).
fn haze_weight(up: f32) -> f32 {
    let h = g.haze.w;
    return 1.0 - exp(-h * h * 0.035 / max(up, 0.03));
}

/// Haze lit from behind: looking towards a low sun, even light haze glows in its colour
/// (Bryce's sunset presets are mostly haze colour around the sun).
fn haze_glow(d: vec3<f32>) -> f32 {
    let toward = max(dot(d, g.sun_dir.xyz), 0.0);
    let low_sun = 1.0 - smoothstep(0.0, 0.5, g.sun_dir.y);
    return clamp(g.haze.w * 1.6, 0.0, 1.0) * pow(toward, 3.0) * low_sun * step(0.0, g.sun_dir.y + 0.1);
}

fn sky_color(d: vec3<f32>) -> vec3<f32> {
    let up = clamp(d.y, 0.0, 1.0);
    if (g.wash.w > 0.5) {
        // Atmosphere Off: a flat background; haze still blends its colour in.
        return mix(g.dome.rgb, g.haze.rgb, haze_weight(up));
    }
    // Bryce's horizon colour is a thin band right at the horizon.
    var c = mix(g.horizon.rgb, g.dome.rgb, 1.0 - exp(-up * 20.0));
    let haze = max(haze_weight(up), haze_glow(d));
    c = mix(c, g.haze.rgb, haze);

    if (d.y > 0.01 && g.clouds.x > -1.0) {
        let cover = clamp(0.5 + g.clouds.x * 0.25, 0.0, 1.0);
        let lit = 0.7 + 0.3 * max(dot(normalize(vec3<f32>(0.0, 1.0, 0.0) + g.sun_dir.xyz), vec3<f32>(0.0, 1.0, 0.0)), 0.0);
        if (has_layer(2.0)) {
            // Stratus: a high, thin, stretched layer.
            let s = cloud_density(d * vec3<f32>(0.35, 1.0, 1.0), g.clouds.w * 70.0, 0.0012 + 0.003 * g.clouds.y, cover * 0.8, 0.5);
            c = mix(c, mix(g.stratus.rgb * lit, g.haze.rgb, haze * 0.6), s * 0.6);
        }
        if (has_layer(1.0)) {
            let s = cloud_density(d, g.clouds.w * 40.0, 0.0005 + 0.002 * g.clouds.y, cover, 0.25 + 0.1 * abs(g.clouds.z));
            // Clouds sit in front of most of the haze.
            c = mix(c, mix(g.cumulus.rgb * lit, g.haze.rgb, haze * 0.6), s);
        }
    }
    c += g.wash.rgb * 0.08;

    let ang = acos(clamp(dot(d, g.sun_dir.xyz), -1.0, 1.0));
    c += g.halo_color.rgb * exp(-ang * 14.0) * 0.25;
    c = mix(c, g.sun_color.rgb * 1.5, smoothstep(0.022, 0.016, ang));
    return c;
}

/// Haze with distance, then height fog. `y` is the world height of the shaded point.
fn atmosphere(c0: vec3<f32>, dist: f32, y: f32) -> vec3<f32> {
    var c = c0;
    // Distant ground fades into the sky colour at the horizon.
    let hz = 1.0 - exp(-dist * (0.0005 + g.haze.w * g.haze.w * 0.0012));
    let far = mix(g.horizon.rgb, g.haze.rgb, haze_weight(0.0));
    c = mix(c, far, hz);
    if (g.fog.w > 0.0) {
        let fh = max(g.extra.x * 20.0, 1.0);
        let f = g.fog.w * exp(-max(y, 0.0) / fh) * (1.0 - exp(-min(dist, 4000.0) * 0.002));
        c = mix(c, g.fog.rgb, clamp(f, 0.0, 1.0));
    }
    return c;
}

/// 1 = lit, 0 = in shadow. 3×3 PCF.
fn sun_visibility(p: vec3<f32>, n: vec3<f32>) -> f32 {
    if (g.extra.z < 0.5 || g.sun_dir.y <= 0.0) {
        return 1.0;
    }
    let lp = g.light_vp * vec4<f32>(p + n * 0.05, 1.0);
    let uv = lp.xy * vec2<f32>(0.5, -0.5) + 0.5;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || lp.z > 1.0) {
        return 1.0;
    }
    let texel = 1.0 / vec2<f32>(textureDimensions(shadow_map));
    var s = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            s += textureSampleCompareLevel(shadow_map, shadow_cmp, uv + vec2<f32>(f32(x), f32(y)) * texel, lp.z - 0.002);
        }
    }
    let lit = s / 9.0;
    return mix(1.0, lit, clamp(g.cumulus.w, 0.0, 1.0));
}

/// Light reaching a surface facing `n` at `p`: the sun (shadowed) plus the sky's fill.
fn irradiance(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let ndl = max(dot(n, g.sun_dir.xyz), 0.0);
    let vis = sun_visibility(p, n);
    let sky_fill = mix(g.horizon.rgb, g.dome.rgb, n.y * 0.5 + 0.5) * 0.15;
    let ambient = g.ambient.rgb * g.ambient.w * 0.35 + sky_fill + g.wash.rgb * (1.0 - g.wash.w) * 0.15;
    return g.light.rgb * g.sun_dir.w * ndl * vis + ambient;
}

fn shade(albedo: vec3<f32>, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return albedo * irradiance(p, n);
}

/// What a mirror sees looking along `d`: the sky above, a plain lit ground below.
fn environment(d: vec3<f32>) -> vec3<f32> {
    if (d.y >= 0.0) {
        return sky_color(d);
    }
    return mix(vec3<f32>(0.55, 0.53, 0.5) * (g.light.rgb * g.sun_dir.w * max(g.sun_dir.y, 0.0) + 0.3), g.horizon.rgb, exp(d.y * 6.0));
}

fn tone(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + max(c - vec3<f32>(1.0), vec3<f32>(0.0)));
}

fn grid(p: vec2<f32>, dist: f32) -> f32 {
    let w = 0.02 + dist * 0.0015;
    let gg = abs(fract(p / 10.0 + 0.5) - 0.5) * 10.0;
    let line = 1.0 - smoothstep(0.0, w * 10.0, min(gg.x, gg.y));
    return line * exp(-dist * 0.004);
}

// ---------------------------------------------------------------- sky + ground

struct SkyOut { @builtin(position) pos: vec4<f32>, @location(0) ndc: vec2<f32> };

@vertex
fn sky_vs(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var o: SkyOut;
    o.pos = vec4<f32>(p, 0.0, 1.0);
    o.ndc = p;
    return o;
}

struct SkyFrag { @location(0) color: vec4<f32>, @builtin(frag_depth) depth: f32 };

@fragment
fn sky_fs(in: SkyOut) -> SkyFrag {
    let d = normalize(g.cam_fwd.xyz
        + in.ndc.x * g.cam_fwd.w * g.cam_right.w * g.cam_right.xyz
        + in.ndc.y * g.cam_fwd.w * g.cam_up.xyz);
    var out: SkyFrag;
    out.depth = 0.0;
    var c: vec3<f32>;
    if (d.y < 0.0 && g.cam_pos.y > 0.0) {
        let dist = g.cam_pos.y / -d.y;
        let hit = g.cam_pos.xyz + d * dist;
        var col = shade(vec3<f32>(0.55, 0.53, 0.5), hit, vec3<f32>(0.0, 1.0, 0.0));
        if (g.extra.y > 0.5) {
            col = mix(col, vec3<f32>(0.9, 0.9, 0.95), grid(hit.xz, dist) * 0.35);
        }
        c = atmosphere(col, dist, 0.0);
        let clip = g.view_proj * vec4<f32>(hit, 1.0);
        out.depth = clamp(clip.z / clip.w, 0.0, 1.0);
    } else {
        c = sky_color(d);
        if (g.fog.w > 0.0) {
            // Looking out through the fog layer near the horizon.
            let f = g.fog.w * exp(-max(g.cam_pos.y, 0.0) / max(g.extra.x * 20.0, 1.0)) * exp(-max(d.y, 0.0) * 8.0);
            c = mix(c, g.fog.rgb, clamp(f, 0.0, 1.0));
        }
    }
    out.color = vec4<f32>(tone(c), 1.0);
    return out;
}

// ---------------------------------------------------------------- meshes

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
};
struct MeshOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) local: vec3<f32>,
};

@vertex
fn mesh_vs(v: VIn) -> MeshOut {
    let w = obj.model * vec4<f32>(v.pos, 1.0);
    var o: MeshOut;
    o.pos = g.view_proj * w;
    o.world = w.xyz;
    o.normal = (obj.normal * vec4<f32>(v.normal, 0.0)).xyz;
    o.color = mix(vec3<f32>(1.0), v.color, obj.extra.x) * obj.color.rgb;
    o.local = v.pos;
    return o;
}

@fragment
fn mesh_fs(in: MeshOut) -> @location(0) vec4<f32> {
    // Imported models often have inconsistent winding, so light both sides.
    var n = normalize(in.normal);
    let view = normalize(g.cam_pos.xyz - in.world);
    if (dot(n, view) < 0.0) {
        n = -n;
    }
    // A preview of Bryce's material channels, not its renderer: diffuse light, the material's
    // own ambient glow, a highlight, then reflection and see-through mixed in.
    var base = in.color;
    var ambient = obj.ambient.rgb;
    var transparency = obj.transparent.w;
    // A texture supplies colour (rgb) and value (a) to the channels its flags name.
    let tex = textureSample(volume, volume_sampler, (in.local - obj.tex_min.xyz) * obj.tex_scale.xyz);
    let flags = u32(obj.tex_min.w + 0.5);
    if ((flags & TEX_DIFFUSE) != 0u) {
        base = tex.rgb;
    }
    if ((flags & TEX_AMBIENT) != 0u) {
        ambient = tex.rgb * obj.tex_scale.w;
    }
    // A texture-driven transparency cuts the surface away for real (alpha-to-coverage over the
    // 4× MSAA samples): high values are solid (a cloud's dense parts), low ones see-through.
    var coverage = 1.0;
    if ((flags & TEX_TRANSPARENCY) != 0u) {
        coverage = tex.a;
        transparency = 0.0;
    }
    // Ambience is light the surface gives off in its ambient colour, tinted by the sky's ambient.
    var c = base * obj.ambient.w * irradiance(in.world, n) + ambient * g.ambient.rgb;
    let metal = obj.extra.y;
    let reflection = obj.specular.w;
    if (reflection > 0.0) {
        let mirror = environment(reflect(-view, n));
        c = mix(c, mirror * mix(vec3<f32>(1.0), base, metal), reflection);
    }
    if (transparency > 0.0) {
        let behind = environment(-view) * obj.transparent.rgb;
        c = mix(c, behind, transparency);
    }
    let h = normalize(view + g.sun_dir.xyz);
    c += obj.specular.rgb * g.light.rgb * g.sun_dir.w * pow(max(dot(n, h), 0.0), 48.0) * sun_visibility(in.world, n);
    c = atmosphere(c, length(g.cam_pos.xyz - in.world), in.world.y);
    if (obj.color.w > 0.5) {
        let rim = pow(1.0 - max(dot(n, view), 0.0), 2.5);
        c = mix(c, vec3<f32>(1.0, 0.62, 0.15), 0.12 + 0.75 * rim);
    }
    return vec4<f32>(tone(c), coverage);
}

// ---------------------------------------------------------------- shadow map

@vertex
fn shadow_vs(v: VIn) -> @builtin(position) vec4<f32> {
    return g.light_vp * obj.model * vec4<f32>(v.pos, 1.0);
}
