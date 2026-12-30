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
    sun_dir: vec4<f32>,    // where the sky draws the sun
    sun_color: vec4<f32>,  // disc colour; w = disc radius (radians)
    halo_color: vec4<f32>, // the glow around the sun; w = its exponent, 0 without a sky
    horizon: vec4<f32>,    // horizon colour for the current sky mode (computed on the CPU)
    dome: vec4<f32>,       // zenith colour for the current sky mode
    ambient: vec4<f32>,    // w = ambient intensity
    haze: vec4<f32>,       // w = haze amount
    fog: vec4<f32>,        // w = fog amount
    clouds: vec4<f32>,     // x cover, y frequency, z amplitude, w height
    cumulus: vec4<f32>,    // w = shadow intensity
    extra: vec4<f32>,      // x fog height, y show grid, z shadows on, w default ground on
    light: vec4<f32>,      // sun light colour
    stratus: vec4<f32>,    // stratus colour; w = layer bits (1 cumulus, 2 stratus)
    wash: vec4<f32>,       // Sky Dome colour wash; w = 1 in Atmosphere Off mode
    key: vec4<f32>,        // towards the light (sun, or moon at night); w = its intensity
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
    extra: vec4<f32>,       // x = use the mesh's colours, y = metallicity, z = specularity, w = bump
    tex_min: vec4<f32>,     // texture volume corner (object space); w = TEX_* flags
    tex_scale: vec4<f32>,   // 1 / texture volume size; w = ambience
    shine: vec4<f32>,       // x = highlight exponent (Bryce's 255·(1 − halo)), y = carries the grid, z = infinite plane, w = refraction index
    picture_center: vec4<f32>, // w = wrap code (mapping.rs, PictureWrap)
    picture_half: vec4<f32>,   // inverse half size; w = offset
    picture: vec4<f32>,        // xy = repeats, z = TEX_* flags
};
@group(1) @binding(0) var<uniform> obj: Object;
// The material's procedural texture, baked over the object's bounds (renderer.rs, textures.rs).
@group(2) @binding(0) var volume: texture_3d<f32>;
@group(2) @binding(1) var volume_sampler: sampler;
// The material's picture, repeating in both directions.
@group(3) @binding(0) var picture: texture_2d<f32>;
@group(3) @binding(1) var picture_sampler: sampler;
const TEX_DIFFUSE: u32 = 1u;
const TEX_AMBIENT: u32 = 2u;
const TEX_TRANSPARENCY: u32 = 4u;
const TEX_SPECULAR: u32 = 8u;
const TEX_BUMP: u32 = 16u;
// How far a bump texture tilts the surface: per unit of bump, per unit change of the texture's
// value across the whole volume. Picked by eye against the ray tracer.
const BUMP_TILT: f32 = 0.08;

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

/// World units per Bryce unit, which haze and fog are measured in.
const BRYCE_UNIT: f32 = 10.0;

/// How much of the haze colour replaces each channel over `dist` Bryce units. The same as
/// `vybe_render::sky` (docs/formats/sky.md): keep the two together.
fn haze_weights(dist: f32) -> vec3<f32> {
    let h = g.haze.w;
    let past = max(dist - 4.8828125, 0.0);
    let over = max(390.625 - h * 76.171875, 1.0);
    let bright = (g.haze.x + g.haze.y + g.haze.z) / 3.0;
    let height = 4.0 * abs(g.sun_dir.y);
    let k = vec3<f32>(
        1.0 + (max(2.0 - height, 0.5) - 1.0) * bright,
        1.0,
        1.0 + (max(height, 0.5) - 1.0) * bright,
    ) * (1.0 - exp(-2.4 * h));
    return 1.0 - exp(-k * (past / over));
}

/// Height fog, then distance haze, for `c` seen `dist` world units away along `d`.
fn atmosphere(c0: vec3<f32>, d: vec3<f32>, dist0: f32) -> vec3<f32> {
    var c = c0;
    var dist = min(dist0 / BRYCE_UNIT, 1.0e9);
    let fog_height = g.extra.x;
    if (g.fog.w > 0.0 && fog_height > 0.0 && dist > 0.390625) {
        let eye = g.cam_pos.y / BRYCE_UNIT;
        let near = max(1.0 - (eye + 0.390625 * d.y) / fog_height, 0.0);
        let far = max(1.0 - (eye + dist * d.y) / fog_height, 0.0);
        let thick = (near + far) / 2.0 * (dist - 0.390625) * min(g.fog.w / 0.1, 1.0);
        let solid = mix(19.53125, 1.0, g.fog.w);
        c = mix(c, g.fog.rgb, clamp(thick / solid, 0.0, 1.0));
    }
    if (g.haze.w > 0.0) {
        if (d.y > 0.0) {
            dist = min(dist, g.clouds.w / (2.0 * d.y));
        }
        c += (g.haze.rgb - c) * haze_weights(dist);
    }
    return c;
}

/// What surfaces see of the sky low down. Not `g.horizon`: under a Bryce sky that is only the
/// glow haze brings in, deep red at sunset.
fn pale_horizon() -> vec3<f32> {
    return mix(mix(g.dome.rgb, g.horizon.rgb, 0.2), vec3<f32>(1.0), 0.15);
}

/// The cloudless sky under Bryce's sun glow.
fn glowing(d: vec3<f32>) -> vec3<f32> {
    let cosine = dot(d, g.sun_dir.xyz);
    let toward = clamp((cosine + 1.0) / 2.0, 0.0, 1.0);
    let hazy = clamp(g.haze.w * 0.2, 0.0, 1.0) * 0.5;
    let low = clamp(1.0 - abs(d.y), 0.0, 1.0);
    var c = mix(g.dome.rgb, g.horizon.rgb, min(hazy * low * low, 1.0));
    c = mix(c, g.halo_color.rgb, pow(toward, g.halo_color.w));
    if (cosine < min(cos(g.sun_color.w), 0.999403)) {
        c = mix(c, g.sun_color.rgb, pow(toward * toward, 170.0));
    } else {
        c = g.sun_color.rgb + 0.305;
    }
    c *= 0.7 + 0.5 * toward;
    let e = g.sun_dir.y;
    let weight = pow(1.0 - toward, 2.0 * g.halo_color.w)
        * exp(-10.0 * max(g.dome.r, max(g.dome.g, g.dome.b)));
    return mix(c, vec3<f32>(-0.5, -0.5, -0.625) * e, weight);
}

fn sky_color(d: vec3<f32>) -> vec3<f32> {
    let up = clamp(d.y, 0.0, 1.0);
    // The sky is hazed as if it were half the cloud height away.
    let dist = g.clouds.w / (2.0 * abs(d.y)) * BRYCE_UNIT;
    if (g.wash.w > 0.5) {
        // Atmosphere Off: a flat background.
        return atmosphere(g.dome.rgb, d, dist);
    }
    var c: vec3<f32>;
    if (g.halo_color.w > 0.0) {
        c = glowing(d);
    } else {
        c = mix(g.horizon.rgb, g.dome.rgb, 1.0 - exp(-up * 20.0));
    }

    if (d.y > 0.01 && g.clouds.x > -1.0) {
        let cover = clamp(0.5 + g.clouds.x * 0.25, 0.0, 1.0);
        let lit = 0.7 + 0.3 * max(dot(normalize(vec3<f32>(0.0, 1.0, 0.0) + g.sun_dir.xyz), vec3<f32>(0.0, 1.0, 0.0)), 0.0);
        if (has_layer(2.0)) {
            // Stratus: a high, thin, stretched layer.
            let s = cloud_density(d * vec3<f32>(0.35, 1.0, 1.0), g.clouds.w * 70.0, 0.0012 + 0.003 * g.clouds.y, cover * 0.8, 0.5);
            c = mix(c, g.stratus.rgb * lit, s * 0.6);
        }
        if (has_layer(1.0)) {
            let s = cloud_density(d, g.clouds.w * 40.0, 0.0005 + 0.002 * g.clouds.y, cover, 0.25 + 0.1 * abs(g.clouds.z));
            c = mix(c, g.cumulus.rgb * lit, s);
        }
    }
    c = atmosphere(c, d, dist);
    if (g.halo_color.w > 0.0) {
        return c;
    }
    c += g.wash.rgb * 0.08;

    let ang = acos(clamp(dot(d, g.sun_dir.xyz), -1.0, 1.0));
    c += g.halo_color.rgb * exp(-ang * 14.0) * 0.25;
    c = mix(c, g.sun_color.rgb * 1.5, smoothstep(0.022, 0.016, ang));
    return c;
}

/// 1 = lit, 0 = in shadow. 3×3 PCF.
fn sun_visibility(p: vec3<f32>, n: vec3<f32>) -> f32 {
    if (g.extra.z < 0.5 || g.key.y <= 0.0) {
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
    let ndl = max(dot(n, g.key.xyz), 0.0);
    let vis = sun_visibility(p, n);
    let sky_fill = mix(pale_horizon(), g.dome.rgb, n.y * 0.5 + 0.5) * 0.15;
    let ambient = g.ambient.rgb * g.ambient.w * 0.35 + sky_fill + g.wash.rgb * (1.0 - g.wash.w) * 0.15;
    return g.light.rgb * g.key.w * ndl * vis + ambient;
}

fn shade(albedo: vec3<f32>, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return albedo * irradiance(p, n);
}

/// What a mirror sees looking along `d`: the sky above, a plain lit ground below.
fn environment(d: vec3<f32>) -> vec3<f32> {
    if (d.y >= 0.0) {
        return sky_color(d);
    }
    return mix(vec3<f32>(0.55, 0.53, 0.5) * (g.light.rgb * g.key.w * max(g.key.y, 0.0) + 0.3), pale_horizon(), exp(d.y * 6.0));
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
    if (g.extra.w > 0.5 && d.y < 0.0 && g.cam_pos.y > 0.0) {
        let dist = g.cam_pos.y / -d.y;
        let hit = g.cam_pos.xyz + d * dist;
        var col = shade(vec3<f32>(0.55, 0.53, 0.5), hit, vec3<f32>(0.0, 1.0, 0.0));
        if (g.extra.y > 0.5) {
            col = mix(col, vec3<f32>(0.9, 0.9, 0.95), grid(hit.xz, dist) * 0.35);
        }
        c = atmosphere(col, d, dist);
        let clip = g.view_proj * vec4<f32>(hit, 1.0);
        out.depth = clamp(clip.z / clip.w, 0.0, 1.0);
    } else {
        c = sky_color(d);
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

// Added to the wrap code when the picture is mirrored.
const PICTURE_MIRRORED: u32 = 16u;
// Added when the picture covers only the near half of a sphere (PictureFrame::half).
const PICTURE_HALF: u32 = 32u;

// Where object-space point p falls on the picture, u rightwards and v upwards, in images.
// The same as PictureFrame::uv in vybe-render's mapping.rs.
fn picture_uv(p: vec3<f32>) -> vec2<f32> {
    let n = (p - obj.picture_center.xyz) * obj.picture_half.xyz;
    let code = u32(obj.picture_center.w + 0.5);
    let kind = code % PICTURE_MIRRORED;
    let far = select(n.z < 0.0, n.y < 0.0, kind == 5u);
    if (code >= PICTURE_HALF && far) {
        return vec2<f32>(obj.picture_half.w, obj.picture.w) * obj.picture.xy - 0.5;
    }
    let around = fract(atan2(n.x, n.z) / 6.2831853 + 0.75);
    // Kept inside the top and bottom edges (PICTURE_EDGE).
    let edge = 1.0 / 512.0;
    var uv = vec2<f32>(around, clamp((n.y + 1.0) * 0.5, edge, 1.0 - edge));
    if (kind == 0u) {
        uv.y = clamp(atan2(n.y, length(n.xz)) / 3.14159265 + 0.5, edge, 1.0 - edge);
    } else if (kind == 2u) {
        let a = abs(n);
        if (a.y >= a.x && a.y >= a.z) {
            uv = (vec2<f32>(n.x, -n.z * sign(n.y)) + 1.0) * 0.5;
        } else if (a.x >= a.z) {
            uv = (vec2<f32>(-n.z * sign(n.x), n.y) + 1.0) * 0.5;
        } else {
            uv = (vec2<f32>(n.x * sign(n.z), n.y) + 1.0) * 0.5;
        }
    } else if (kind == 3u) {
        uv = (vec2<f32>(n.x, -n.z) + 1.0) * 0.5;
    } else if (kind == 4u) {
        uv = n.xy * 0.5;
    } else if (kind == 5u) {
        uv = vec2<f32>(n.x, -n.z) * 0.5;
    }
    let at = (uv + vec2<f32>(obj.picture_half.w, obj.picture.w)) * obj.picture.xy;
    if ((code / PICTURE_MIRRORED) % 2u == 0u) {
        return at;
    }
    // Every other image turned over: 0 up to 1 and back (vybe_formats::texture::mirror).
    return min(vec2<f32>(1.0) - abs(at - 2.0 * floor(at * 0.5) - 1.0), vec2<f32>(0.99));
}

/// Without multisampling, see-through parts are cut out whole.
override cutout: f32 = 0.0;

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
    let uvw = (in.local - obj.tex_min.xyz) * obj.tex_scale.xyz;
    let tex = textureSample(volume, volume_sampler, uvw);
    let flags = u32(obj.tex_min.w + 0.5);
    // A bump texture tilts the normal down the slope of its value (as Bryce's n − k·bump·∇v),
    // the slope read from neighbouring cells of the baked volume.
    if ((flags & TEX_BUMP) != 0u) {
        let h = 1.0 / f32(textureDimensions(volume).x);
        let dv = vec3<f32>(
            textureSample(volume, volume_sampler, uvw + vec3<f32>(h, 0.0, 0.0)).a
                - textureSample(volume, volume_sampler, uvw - vec3<f32>(h, 0.0, 0.0)).a,
            textureSample(volume, volume_sampler, uvw + vec3<f32>(0.0, h, 0.0)).a
                - textureSample(volume, volume_sampler, uvw - vec3<f32>(0.0, h, 0.0)).a,
            textureSample(volume, volume_sampler, uvw + vec3<f32>(0.0, 0.0, h)).a
                - textureSample(volume, volume_sampler, uvw - vec3<f32>(0.0, 0.0, h)).a,
        ) / (2.0 * h);
        // Into world directions, without the object's size.
        let m = mat3x3<f32>(obj.model[0].xyz, obj.model[1].xyz, obj.model[2].xyz);
        var g = m * dv / max(length(obj.model[0].xyz), 1e-6);
        g -= n * dot(n, g);
        n = normalize(n - BUMP_TILT * obj.extra.w * g);
    }
    var specular = obj.specular.rgb;
    if ((flags & TEX_SPECULAR) != 0u) {
        specular = tex.rgb * obj.extra.z;
    }
    if ((flags & TEX_DIFFUSE) != 0u) {
        base = tex.rgb;
    }
    if ((flags & TEX_AMBIENT) != 0u) {
        ambient = tex.rgb * obj.tex_scale.w;
    }
    // A picture wins over the procedural texture on the channels it takes. Its rows run
    // downwards; v runs upwards. Sampled at the finest level, so the wrap's seam stays sharp.
    let pic_uv = picture_uv(in.local);
    let pic = textureSampleLevel(picture, picture_sampler, vec2<f32>(pic_uv.x, -pic_uv.y), 0.0);
    let pic_flags = u32(obj.picture.z + 0.5);
    if ((pic_flags & TEX_DIFFUSE) != 0u) {
        base = pic.rgb;
    }
    if ((pic_flags & TEX_AMBIENT) != 0u) {
        ambient = pic.rgb * obj.tex_scale.w;
    }
    // A texture-driven transparency cuts the surface away for real (alpha-to-coverage over the
    // 4× MSAA samples): high values are solid (a cloud's dense parts), low ones see-through.
    var coverage = 1.0;
    if ((flags & TEX_TRANSPARENCY) != 0u) {
        coverage = tex.a;
        transparency = 0.0;
    }
    if ((pic_flags & TEX_TRANSPARENCY) != 0u) {
        coverage = pic.a;
        transparency = 0.0;
    }
    // Ambience is light the surface gives off in its ambient colour, tinted by the sky's ambient.
    var c = base * obj.ambient.w * irradiance(in.world, n) + ambient * g.ambient.rgb;
    let metal = obj.extra.y;
    // See-through surfaces reflect more, and let less through, towards grazing angles (Bryce's
    // Fresnel term, docs/formats/shading.md).
    var reflection = obj.specular.w;
    let ior = obj.shine.w;
    if (transparency > 0.0 && ior > 1.0) {
        let f = 1.0 - exp(-10.0 * (ior - 1.0));
        let p = pow(0.98 * abs(dot(n, view)), 0.8);
        reflection = min(reflection + transparency * f * (1.0 - p), 1.0);
        transparency *= 1.0 + f * (p - 1.0);
    }
    if (reflection > 0.0) {
        let mirror = environment(reflect(-view, n));
        c = mix(c, mirror * mix(vec3<f32>(1.0), base, metal), reflection);
    }
    if (obj.shine.z > 0.5) {
        // A see-through plane (water, a thin cloud veil) really shows what's beyond it: it
        // covers only part of each pixel, like texture-driven transparency.
        coverage = min(coverage, 1.0 - transparency);
    } else if (transparency > 0.0) {
        let behind = environment(-view) * obj.transparent.rgb;
        c = mix(c, behind, transparency);
    }
    let h = normalize(view + g.key.xyz);
    c += specular * g.light.rgb * g.key.w * pow(max(dot(n, h), 0.0), max(obj.shine.x, 1.0)) * sun_visibility(in.world, n);
    let dist = length(g.cam_pos.xyz - in.world);
    // A ground plane carries the grid the default ground would.
    if (obj.shine.y > 0.5 && g.extra.y > 0.5) {
        c = mix(c, vec3<f32>(0.9, 0.9, 0.95), grid(in.world.xz, dist) * 0.35);
    }
    c = atmosphere(c, normalize(in.world - g.cam_pos.xyz), dist);
    if (obj.color.w > 0.5) {
        // An endless plane seen edge-on would be all rim: it gets a light, even tint instead.
        var rim = pow(1.0 - max(dot(n, view), 0.0), 2.5);
        if (obj.shine.z > 0.5) {
            rim = 0.0;
        }
        c = mix(c, vec3<f32>(1.0, 0.62, 0.15), 0.12 + 0.75 * rim);
    }
    return vec4<f32>(tone(c), coverage);
}

// ---------------------------------------------------------------- shadow map

@vertex
fn shadow_vs(v: VIn) -> @builtin(position) vec4<f32> {
    return g.light_vp * obj.model * vec4<f32>(v.pos, 1.0);
}
