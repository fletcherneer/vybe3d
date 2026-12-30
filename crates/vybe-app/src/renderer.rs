//! Live viewport renderer. Each frame, inside egui-wgpu's `prepare`, it renders the scene
//! offscreen (shadow map → sky/ground → meshes, 4× MSAA, reverse-Z depth) and `paint` blits the
//! result into the panel. GPU state lives in egui-wgpu's callback resources.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui;
use egui_wgpu::wgpu;
use glam::Mat4;
use wgpu::util::DeviceExt;

use vybe_core::material::{Shading, TextureUse};
use vybe_core::mesh::Mesh;

use crate::textures::Volume;
use vybe_formats::preview::Preview;
use vybe_render::mapping::PictureFrame;

/// Samples per pixel with anti-aliasing on (every graphics card has 4).
const SMOOTH_SAMPLES: u32 = 4;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Bytes between objects' uniforms: room for `ObjectUniform`, in steps of the 256-byte offset
/// alignment every wgpu device accepts.
const OBJECT_STRIDE: u64 = 512;

/// Added to the wrap code of a mirrored picture (scene.wgsl).
const PICTURE_MIRRORED: u32 = 16;
/// Added when the picture covers only the near half of a sphere (scene.wgsl).
const PICTURE_HALF: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Globals {
    pub view_proj: [[f32; 4]; 4],
    pub light_vp: [[f32; 4]; 4],
    pub cam_pos: [f32; 4],
    pub cam_fwd: [f32; 4],
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub halo_color: [f32; 4],
    pub horizon: [f32; 4],
    pub dome: [f32; 4],
    pub ambient: [f32; 4],
    pub haze: [f32; 4],
    pub fog: [f32; 4],
    pub clouds: [f32; 4],
    pub cumulus: [f32; 4],
    pub extra: [f32; 4],
    pub light: [f32; 4],
    /// Stratus colour; w = cloud layer bits (1 cumulus, 2 stratus).
    pub stratus: [f32; 4],
    /// Sky Dome colour wash; w = 1 in Atmosphere Off mode.
    pub wash: [f32; 4],
    /// Towards the light that lights the scene (the sun, or the moon); w = its intensity.
    pub key: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    normal: [[f32; 4]; 4],
    /// Base colour; w = 1 when selected.
    color: [f32; 4],
    /// Ambient colour × ambience; w = diffusion.
    ambient: [f32; 4],
    /// Specular colour × specularity; w = reflection.
    specular: [f32; 4],
    /// Transparent colour; w = transparency.
    transparent: [f32; 4],
    /// x = 1 to multiply in the mesh's own colours, y = metallicity, z = specularity,
    /// w = bump.
    extra: [f32; 4],
    /// The texture volume's corner in object space; w = texture flags (`TEX_*`).
    tex_min: [f32; 4],
    /// 1 / the volume's size in object space; w = ambience.
    tex_scale: [f32; 4],
    /// x = the highlight's exponent, y = 1 to draw the ground grid on it (a ground plane),
    /// z = 1 for an infinite plane, w = refraction index.
    shine: [f32; 4],
    /// The picture's frame: centre (w = wrap code), see `PictureFrame`.
    picture_center: [f32; 4],
    /// Its inverse half size; w = the offset in u (v's is in `picture.w`).
    picture_half: [f32; 4],
    /// x, y = repeats across and up; z = the channels it supplies (`TEX_*`, 0 = no picture).
    picture: [f32; 4],
}

/// A picture on an object, as the viewport draws it.
#[derive(Clone)]
pub struct DrawPicture {
    pub image: Arc<Preview>,
    pub frame: PictureFrame,
    pub diffuse: bool,
    pub ambient: bool,
    pub transparency: bool,
}

/// Which channels the object's texture volume supplies (bits of `tex_min.w`; see scene.wgsl).
const TEX_DIFFUSE: u32 = 1;
const TEX_AMBIENT: u32 = 2;
const TEX_TRANSPARENCY: u32 = 4;
const TEX_SPECULAR: u32 = 8;
const TEX_BUMP: u32 = 16;

// Every object's uniforms sit in one buffer, OBJECT_STRIDE apart.
const _: () = assert!(size_of::<ObjectUniform>() as u64 <= OBJECT_STRIDE);

pub struct Draw {
    pub mesh: Arc<Mesh>,
    pub model: Mat4,
    pub shading: Shading,
    pub selected: bool,
    /// The material's baked texture and the channels that take it.
    pub texture: Option<(Arc<Volume>, TextureUse)>,
    /// The material's picture, which wins over the volume on the channels it takes.
    pub picture: Option<DrawPicture>,
    /// An infinite plane: left out of the shadow map (a cloud plane would shadow everything,
    /// as the shadow map doesn't see through textures), and selected with an even tint.
    pub infinite: bool,
    /// Carries the ground grid (a ground plane, standing in for the default ground).
    pub grid: bool,
}

/// Everything needed to render one frame.
pub struct Frame {
    pub globals: Globals,
    pub draws: Vec<Draw>,
    /// Physical pixel size of the viewport.
    pub size: [u32; 2],
}

fn object_uniform(d: &Draw) -> ObjectUniform {
    let s = &d.shading;
    let v4 = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    ObjectUniform {
        model: d.model.to_cols_array_2d(),
        normal: d.model.inverse().transpose().to_cols_array_2d(),
        color: v4(s.base, flag(d.selected)),
        ambient: v4(s.ambient, s.diffusion),
        specular: v4(s.specular, s.reflection),
        transparent: v4(s.transparent, s.transparency),
        extra: [flag(s.mesh_colors), s.metallicity, s.specularity, s.bump],
        tex_min: match &d.texture {
            Some((v, u)) => {
                let bit = |on: bool, b: u32| if on { b } else { 0 };
                let flags = bit(u.diffuse, TEX_DIFFUSE)
                    | bit(u.ambient, TEX_AMBIENT)
                    | bit(u.transparency, TEX_TRANSPARENCY)
                    | bit(u.specular, TEX_SPECULAR)
                    | bit(u.bump, TEX_BUMP);
                [v.min.x, v.min.y, v.min.z, flags as f32]
            }
            None => [0.0; 4],
        },
        tex_scale: match &d.texture {
            Some((v, _)) => {
                let r = v.extent.recip();
                [r.x, r.y, r.z, s.ambience]
            }
            None => [1.0, 1.0, 1.0, s.ambience],
        },
        shine: [s.shininess, flag(d.grid), flag(d.infinite), s.refraction],
        picture_center: d.picture.as_ref().map_or([0.0; 4], |p| {
            let c = p.frame.center;
            let mirrored = if p.frame.mirrored {
                PICTURE_MIRRORED
            } else {
                0
            };
            let half = if p.frame.half { PICTURE_HALF } else { 0 };
            [
                c.x,
                c.y,
                c.z,
                (p.frame.kind as u32 + mirrored + half) as f32,
            ]
        }),
        picture_half: d.picture.as_ref().map_or([0.0; 4], |p| {
            let h = p.frame.inverse_half;
            [h.x, h.y, h.z, p.frame.offset[0]]
        }),
        picture: d.picture.as_ref().map_or([0.0; 4], |p| {
            let bit = |on: bool, b: u32| if on { b } else { 0 };
            let flags = bit(p.diffuse, TEX_DIFFUSE)
                | bit(p.ambient, TEX_AMBIENT)
                | bit(p.transparency, TEX_TRANSPARENCY);
            let [u, v] = p.frame.repeats;
            [u, v, flags as f32, p.frame.offset[1]]
        }),
    }
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

struct Targets {
    size: [u32; 2],
    color: wgpu::TextureView,
    /// The finished image (copied out for image export).
    resolve_tex: wgpu::Texture,
    resolve: wgpu::TextureView,
    depth: wgpu::TextureView,
    blit: wgpu::BindGroup,
}

struct Gpu {
    format: wgpu::TextureFormat,
    samples: u32,
    sky: wgpu::RenderPipeline,
    mesh: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    scene_bg: wgpu::BindGroup,
    shadow_globals_bg: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    object_bgl: wgpu::BindGroupLayout,
    objects: wgpu::Buffer,
    objects_bg: wgpu::BindGroup,
    object_capacity: u64,
    blit_bgl: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    meshes: HashMap<u64, GpuMesh>,
    volume_bgl: wgpu::BindGroupLayout,
    /// Bound for objects without a texture (one white texel).
    no_volume: wgpu::BindGroup,
    /// Texture volumes on the GPU, by `Volume::id`.
    volumes: HashMap<u64, wgpu::BindGroup>,
    picture_bgl: wgpu::BindGroupLayout,
    /// Bound for objects without a picture.
    no_picture: wgpu::BindGroup,
    /// Pictures on the GPU, by the image's address; the image is kept so no other can take it.
    pictures: HashMap<usize, (Arc<Preview>, wgpu::BindGroup)>,
    targets: Option<Targets>,
}

fn uniform_entry(binding: u32, dynamic: bool, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}

fn objects_buffer(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    capacity: u64,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("objects"),
        size: capacity * OBJECT_STRIDE,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("objects"),
        layout: bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buf,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<ObjectUniform>() as u64),
            }),
        }],
    });
    (buf, bg)
}

const VERTEX_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: 36,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3],
};

/// Sets up (or, when the quality settings change, rebuilds) the viewport's GPU state.
pub fn init(rs: &egui_wgpu::RenderState, antialiasing: bool, shadow_size: u32) {
    let samples = if antialiasing { SMOOTH_SAMPLES } else { 1 };
    let shadow_size = shadow_size.min(rs.device.limits().max_texture_dimension_2d);
    let device = &rs.device;
    let format = rs.target_format;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("scene"),
        source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
    });
    let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("blit"),
        source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
    });
    let globals_size = size_of::<Globals>() as u64;
    let scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scene"),
        entries: &[
            uniform_entry(0, false, globals_size),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
        ],
    });
    let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("globals"),
        entries: &[uniform_entry(0, false, globals_size)],
    });
    let object_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("object"),
        entries: &[uniform_entry(0, true, size_of::<ObjectUniform>() as u64)],
    });
    let volume_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("volume"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let blit_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("blit"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let picture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("picture"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let layout = |bgls: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: bgls,
            immediate_size: 0,
        })
    };
    let scene_layout = layout(&[Some(&scene_bgl)]);
    let mesh_layout = layout(&[
        Some(&scene_bgl),
        Some(&object_bgl),
        Some(&volume_bgl),
        Some(&picture_bgl),
    ]);
    let shadow_layout = layout(&[Some(&globals_bgl), Some(&object_bgl)]);
    let blit_layout = layout(&[Some(&blit_bgl)]);

    let msaa = wgpu::MultisampleState {
        count: samples,
        ..Default::default()
    };
    let depth = |write: bool, compare| wgpu::DepthStencilState {
        format: DEPTH,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let color_target = [Some(wgpu::ColorTargetState::from(format))];
    let sky = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sky"),
        layout: Some(&scene_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("sky_vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("sky_fs"),
            compilation_options: Default::default(),
            targets: &color_target,
        }),
        primitive: Default::default(),
        depth_stencil: Some(depth(true, wgpu::CompareFunction::Always)),
        multisample: msaa,
        multiview_mask: None,
        cache: None,
    });
    let mesh = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mesh"),
        layout: Some(&mesh_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("mesh_vs"),
            compilation_options: Default::default(),
            buffers: &[Some(VERTEX_LAYOUT)],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("mesh_fs"),
            // Without multisampling there's no coverage to cut see-through parts with.
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("cutout", if antialiasing { 0.0 } else { 1.0 })],
                ..Default::default()
            },
            targets: &color_target,
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(depth(true, wgpu::CompareFunction::Greater)),
        // Coverage from the fragment's alpha: texture-driven transparency (scene.wgsl).
        multisample: wgpu::MultisampleState {
            alpha_to_coverage_enabled: antialiasing,
            ..msaa
        },
        multiview_mask: None,
        cache: None,
    });
    let mut shadow_depth = depth(true, wgpu::CompareFunction::Less);
    shadow_depth.bias = wgpu::DepthBiasState {
        constant: 2,
        slope_scale: 2.0,
        clamp: 0.0,
    };
    let shadow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shadow"),
        layout: Some(&shadow_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("shadow_vs"),
            compilation_options: Default::default(),
            buffers: &[Some(VERTEX_LAYOUT)],
        },
        fragment: None,
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(shadow_depth),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("blit"),
        layout: Some(&blit_layout),
        vertex: wgpu::VertexState {
            module: &blit_shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &blit_shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &color_target,
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    let globals = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("globals"),
        size: globals_size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow map"),
        size: wgpu::Extent3d {
            width: shadow_size,
            height: shadow_size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let shadow_view = shadow_tex.create_view(&Default::default());
    let cmp = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("shadow cmp"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    let linear = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("linear"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene"),
        layout: &scene_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&cmp),
            },
        ],
    });
    let shadow_globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shadow globals"),
        layout: &globals_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals.as_entire_binding(),
        }],
    });
    let no_volume = volume_bind_group(device, &rs.queue, &volume_bgl, 1, &[255; 4], false);
    let white = Preview {
        width: 1,
        height: 1,
        rgb: vec![[255; 3]],
        mask: vec![255],
    };
    let no_picture = picture_bind_group(device, &rs.queue, &picture_bgl, &white);
    let object_capacity = 64;
    let (objects, objects_bg) = objects_buffer(device, &object_bgl, object_capacity);
    rs.renderer.write().callback_resources.insert(Gpu {
        format,
        sky,
        mesh,
        shadow,
        blit,
        globals,
        scene_bg,
        shadow_globals_bg,
        shadow_view,
        object_bgl,
        objects,
        objects_bg,
        object_capacity,
        blit_bgl,
        linear,
        meshes: HashMap::new(),
        volume_bgl,
        no_volume,
        volumes: HashMap::new(),
        picture_bgl,
        no_picture,
        pictures: HashMap::new(),
        targets: None,
        samples,
    });
}

/// Uploads a picture (colour and alpha), repeating and linearly filtered.
fn picture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    image: &Preview,
) -> wgpu::BindGroup {
    let rgba: Vec<u8> = image
        .rgb
        .iter()
        .zip(&image.mask)
        .flat_map(|(&[r, g, b], &a)| [r, g, b, a])
        .collect();
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("picture"),
            size: wgpu::Extent3d {
                width: image.width as u32,
                height: image.height as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &rgba,
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("picture"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("picture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    })
}

/// Uploads a `size³` RGBA volume and binds it with a linearly filtered sampler: clamped at
/// the edges, or mirrored beyond them when `tiled`.
fn volume_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    size: u32,
    rgba: &[u8],
    tiled: bool,
) -> wgpu::BindGroup {
    let extent = wgpu::Extent3d {
        width: size,
        height: size,
        depth_or_array_layers: size,
    };
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("texture volume"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            // Bryce's colours are used as they are (like the material colours), not as sRGB.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        rgba,
    );
    let address = if tiled {
        wgpu::AddressMode::MirrorRepeat
    } else {
        wgpu::AddressMode::ClampToEdge
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("texture volume"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("texture volume"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    })
}

impl Gpu {
    fn targets(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let texture = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let tex = |label, format, samples, usage| {
            texture(label, format, samples, usage).create_view(&Default::default())
        };
        let color = tex(
            "scene msaa",
            self.format,
            self.samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let resolve_tex = texture(
            "scene",
            self.format,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let resolve = resolve_tex.create_view(&Default::default());
        let depth = tex(
            "scene depth",
            DEPTH,
            self.samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let blit = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit"),
            layout: &self.blit_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&resolve),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear),
                },
            ],
        });
        self.targets = Some(Targets {
            size,
            color,
            resolve_tex,
            resolve,
            depth,
            blit,
        });
    }

    fn upload_meshes(&mut self, device: &wgpu::Device, draws: &[Draw]) {
        self.meshes
            .retain(|id, _| draws.iter().any(|d| d.mesh.id == *id));
        for d in draws {
            let m = &d.mesh;
            if self.meshes.contains_key(&m.id) || m.indices.is_empty() {
                continue;
            }
            let mut verts = Vec::with_capacity(m.positions.len() * 9);
            for i in 0..m.positions.len() {
                verts.extend_from_slice(&m.positions[i].to_array());
                verts.extend_from_slice(&m.normals[i].to_array());
                verts.extend_from_slice(&m.colors[i]);
            }
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh vertices"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh indices"),
                contents: bytemuck::cast_slice(&m.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            self.meshes.insert(
                m.id,
                GpuMesh {
                    vertices,
                    indices,
                    count: m.indices.len() as u32,
                },
            );
        }
    }

    fn upload_pictures(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, draws: &[Draw]) {
        let key = |p: &DrawPicture| Arc::as_ptr(&p.image) as usize;
        let used: Vec<&DrawPicture> = draws.iter().filter_map(|d| d.picture.as_ref()).collect();
        self.pictures
            .retain(|k, _| used.iter().any(|p| key(p) == *k));
        for p in used {
            self.pictures.entry(key(p)).or_insert_with(|| {
                let bg = picture_bind_group(device, queue, &self.picture_bgl, &p.image);
                (p.image.clone(), bg)
            });
        }
    }

    fn upload_volumes(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, draws: &[Draw]) {
        let ids = |d: &Draw| d.texture.as_ref().map(|(v, _)| v.id);
        self.volumes
            .retain(|id, _| draws.iter().any(|d| ids(d) == Some(*id)));
        for (v, _) in draws.iter().filter_map(|d| d.texture.as_ref()) {
            if !self.volumes.contains_key(&v.id) {
                let bg =
                    volume_bind_group(device, queue, &self.volume_bgl, v.size, &v.rgba, v.tiled);
                self.volumes.insert(v.id, bg);
            }
        }
    }

    /// Draws every mesh; `textured` also binds each one's texture volume (the shadow pass
    /// doesn't use them).
    fn draw_meshes(&self, pass: &mut wgpu::RenderPass<'_>, draws: &[Draw], textured: bool) {
        for (i, d) in draws.iter().enumerate() {
            let Some(m) = self.meshes.get(&d.mesh.id) else {
                continue;
            };
            if !textured && d.infinite {
                continue;
            }
            pass.set_bind_group(1, &self.objects_bg, &[(i as u64 * OBJECT_STRIDE) as u32]);
            if textured {
                let volume = d
                    .texture
                    .as_ref()
                    .and_then(|(v, _)| self.volumes.get(&v.id));
                pass.set_bind_group(2, volume.unwrap_or(&self.no_volume), &[]);
                let picture = d
                    .picture
                    .as_ref()
                    .and_then(|p| self.pictures.get(&(Arc::as_ptr(&p.image) as usize)));
                pass.set_bind_group(3, picture.map_or(&self.no_picture, |(_, bg)| bg), &[]);
            }
            pass.set_vertex_buffer(0, m.vertices.slice(..));
            pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..m.count, 0, 0..1);
        }
    }

    fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        f: &Frame,
    ) {
        self.targets(device, f.size);
        self.upload_meshes(device, &f.draws);
        self.upload_volumes(device, queue, &f.draws);
        self.upload_pictures(device, queue, &f.draws);
        let needed = f.draws.len().max(1) as u64;
        if needed > self.object_capacity {
            self.object_capacity = needed.next_power_of_two();
            (self.objects, self.objects_bg) =
                objects_buffer(device, &self.object_bgl, self.object_capacity);
        }
        let mut objects = vec![0u8; (needed * OBJECT_STRIDE) as usize];
        for (i, d) in f.draws.iter().enumerate() {
            let u = object_uniform(d);
            let o = i * OBJECT_STRIDE as usize;
            objects[o..o + size_of::<ObjectUniform>()].copy_from_slice(bytemuck::bytes_of(&u));
        }
        queue.write_buffer(&self.objects, 0, &objects);
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&f.globals));

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.shadow);
            pass.set_bind_group(0, &self.shadow_globals_bg, &[]);
            self.draw_meshes(&mut pass, &f.draws, false);
        }
        let Some(t) = &self.targets else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                // With one sample there's nothing to resolve: draw the image directly.
                view: if self.samples > 1 {
                    &t.color
                } else {
                    &t.resolve
                },
                depth_slice: None,
                resolve_target: (self.samples > 1).then_some(&t.resolve),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: if self.samples > 1 {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &self.scene_bg, &[]);
        pass.set_pipeline(&self.sky);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.mesh);
        self.draw_meshes(&mut pass, &f.draws, true);
    }
}

/// A rendered image, 8-bit RGBA (opaque), exactly as the viewport shows it.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The largest image side `render_image` accepts on this GPU.
pub fn max_image_side(rs: &egui_wgpu::RenderState) -> u32 {
    rs.device
        .limits()
        .max_texture_dimension_2d
        .min(MAX_IMAGE_SIDE)
}

/// Caps exports so the 4× multisampled targets stay within reasonable GPU memory (8K UHD).
const MAX_IMAGE_SIDE: u32 = 8192;
pub const MAX_IMAGE_PIXELS: u64 = 7680 * 4320;

/// Renders `frame` off-screen at `frame.size` and reads it back, for image export.
pub fn render_image(rs: &egui_wgpu::RenderState, frame: &Frame) -> Result<Image, String> {
    let [w, h] = frame.size;
    if w == 0
        || h == 0
        || w.max(h) > max_image_side(rs)
        || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS
    {
        return Err(format!("{w}×{h} is too large for this graphics card"));
    }
    let (device, queue) = (&rs.device, &rs.queue);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("export"),
    });
    let (targets, format) = {
        let mut renderer = rs.renderer.write();
        let gpu = renderer
            .callback_resources
            .get_mut::<Gpu>()
            .ok_or("the renderer isn't ready")?;
        // Render into fresh targets of the export size, then give the viewport its own back.
        let viewport = gpu.targets.take();
        gpu.render(device, queue, &mut encoder, frame);
        let targets = std::mem::replace(&mut gpu.targets, viewport);
        (
            targets.ok_or("the renderer couldn't make the image")?,
            gpu.format,
        )
    };
    let swap_rb = match format {
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
        other => return Err(format!("can't export from a {other:?} display")),
    };

    let row = w * 4;
    let padded =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("export readback"),
        size: u64::from(padded) * u64::from(h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        targets.resolve_tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let (tx, rx) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| format!("the graphics card didn't finish: {e}"))?;
    rx.recv()
        .map_err(|_| "the image never arrived".to_string())?
        .map_err(|e| format!("couldn't read the image back: {e}"))?;

    let data = buffer
        .get_mapped_range(..)
        .map_err(|e| format!("couldn't read the image back: {e:?}"))?;
    let rgba = unpack_rows(&data, w, h, padded, swap_rb);
    drop(data);
    buffer.unmap();
    Ok(Image {
        width: w,
        height: h,
        rgba,
    })
}

/// Turns a GPU readback (rows padded to `padded` bytes, BGRA if `swap_rb`) into tight, opaque
/// RGBA rows.
fn unpack_rows(data: &[u8], w: u32, h: u32, padded: u32, swap_rb: bool) -> Vec<u8> {
    let row = w as usize * 4;
    let mut rgba = Vec::with_capacity(row * h as usize);
    for y in 0..h as usize {
        let line = &data[y * padded as usize..][..row];
        for px in line.as_chunks::<4>().0 {
            let [a, b, c] = if swap_rb {
                [px[2], px[1], px[0]]
            } else {
                [px[0], px[1], px[2]]
            };
            rgba.extend_from_slice(&[a, b, c, 255]);
        }
    }
    rgba
}

struct SceneCallback(Frame);

impl egui_wgpu::CallbackTrait for SceneCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        res: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = res.get_mut::<Gpu>() {
            gpu.render(device, queue, encoder, &self.0);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        res: &egui_wgpu::CallbackResources,
    ) {
        if let Some(t) = res
            .get::<Gpu>()
            .and_then(|g| g.targets.as_ref().map(|t| (g, t)))
        {
            pass.set_pipeline(&t.0.blit);
            pass.set_bind_group(0, &t.1.blit, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

pub fn paint(ui: &egui::Ui, rect: egui::Rect, frame: Frame) {
    if frame.size[0] == 0 || frame.size[1] == 0 {
        return;
    }
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
        rect,
        SceneCallback(frame),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_rows_are_unpadded_and_swizzled() {
        // 2×2 image, rows padded to 12 bytes; pixels stored BGRA with junk alpha and padding.
        let data = [
            3, 2, 1, 0, 6, 5, 4, 0, 99, 99, 99, 99, //
            9, 8, 7, 0, 12, 11, 10, 0, 99, 99, 99, 99,
        ];
        assert_eq!(
            unpack_rows(&data, 2, 2, 12, true),
            [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
        );
        assert_eq!(
            unpack_rows(&data, 2, 2, 12, false)[..4],
            [3, 2, 1, 255],
            "RGBA displays keep the channel order"
        );
    }

    /// The material reaches the shader in the slots scene.wgsl reads it from.
    #[test]
    fn the_scene_shader_is_valid_wgsl() {
        use egui_wgpu::wgpu::naga;
        let module = naga::front::wgsl::parse_str(include_str!("scene.wgsl"))
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(include_str!("scene.wgsl"))));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{e:?}"));
    }

    #[test]
    fn textured_objects_name_their_texture_channels() {
        let v = Arc::new(Volume {
            id: 1,
            size: 1,
            rgba: vec![0; 4],
            min: glam::Vec3::new(-1.0, 0.0, -2.0),
            extent: glam::Vec3::new(2.0, 4.0, 8.0),
            tiled: false,
        });
        let m = vybe_core::material::ObjectMaterial::default();
        let u = TextureUse {
            texture: 9,
            diffuse: false,
            ambient: true,
            transparency: true,
            specular: false,
            bump: true,
        };
        let d = Draw {
            mesh: vybe_core::mesh::Primitive::Cube.mesh(),
            model: Mat4::IDENTITY,
            shading: m.shading(),
            selected: false,
            texture: Some((v, u)),
            picture: None,
            infinite: false,
            grid: false,
        };
        let o = object_uniform(&d);
        assert_eq!(
            o.tex_min,
            [
                -1.0,
                0.0,
                -2.0,
                (TEX_AMBIENT | TEX_TRANSPARENCY | TEX_BUMP) as f32
            ]
        );
        assert_eq!(o.tex_scale, [0.5, 0.25, 0.125, m.material.ambience.value]);
        assert_eq!(o.picture, [0.0; 4], "no picture");
        let plain = object_uniform(&Draw { texture: None, ..d });
        assert_eq!(plain.tex_min[3], 0.0, "no texture, no flags");
        let frame = PictureFrame::new(
            2,
            [0.08; 3],
            [0.0; 3],
            Some(vybe_core::mesh::Primitive::Sphere),
            (-glam::Vec3::ONE, glam::Vec3::ONE),
            glam::Vec3::ONE,
            false,
        );
        let pictured = object_uniform(&Draw {
            picture: Some(DrawPicture {
                image: Arc::new(Preview {
                    width: 1,
                    height: 1,
                    rgb: vec![[0; 3]],
                    mask: vec![0],
                }),
                frame,
                diffuse: true,
                ambient: false,
                transparency: true,
            }),
            ..plain_draw()
        });
        assert_eq!(
            pictured.picture_center, [0.0; 4],
            "centred, wrapped as a sphere"
        );
        assert_eq!(pictured.picture_half, [1.0, 1.0, 1.0, 0.0]);
        let repeats = vybe_core::material::picture_repeats(0.08) as f32;
        assert_eq!(
            pictured.picture,
            [
                repeats,
                repeats,
                (TEX_DIFFUSE | TEX_TRANSPARENCY) as f32,
                0.0
            ]
        );
        // An Object Front picture covers only the front of a sphere: the shader is told.
        let front = PictureFrame::new(
            10,
            [0.0; 3],
            [0.0; 3],
            Some(vybe_core::mesh::Primitive::Sphere),
            (-glam::Vec3::ONE, glam::Vec3::ONE),
            glam::Vec3::ONE,
            false,
        );
        let mut picture = DrawPicture {
            image: Arc::new(Preview {
                width: 1,
                height: 1,
                rgb: vec![[0; 3]],
                mask: vec![0],
            }),
            frame: front,
            diffuse: true,
            ambient: false,
            transparency: false,
        };
        let code = |picture: &DrawPicture| {
            object_uniform(&Draw {
                picture: Some(picture.clone()),
                ..plain_draw()
            })
            .picture_center[3]
        };
        assert_eq!(code(&picture), (4 + PICTURE_HALF) as f32);
        picture.frame.half = false;
        assert_eq!(code(&picture), 4.0);
    }

    fn plain_draw() -> Draw {
        Draw {
            mesh: vybe_core::mesh::Primitive::Cube.mesh(),
            model: Mat4::IDENTITY,
            shading: vybe_core::material::ObjectMaterial::default().shading(),
            selected: false,
            texture: None,
            picture: None,
            infinite: false,
            grid: false,
        }
    }

    #[test]
    fn object_uniforms_carry_the_material() {
        let mut m = vybe_core::material::ObjectMaterial::with_color([0.25, 0.5, 0.75]);
        m.material.specularity.value = 0.5;
        m.material.reflection.value = 0.25;
        m.material.transparency.value = 0.125;
        m.material.metallicity.value = 1.0;
        m.material.bump.value = 0.75;
        let d = Draw {
            mesh: vybe_core::mesh::Primitive::Cube.mesh(),
            model: Mat4::from_translation(glam::Vec3::X),
            shading: m.shading(),
            selected: true,
            texture: None,
            picture: None,
            infinite: false,
            grid: true,
        };
        let u = object_uniform(&d);
        assert_eq!(u.color, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(
            u.ambient,
            [0.2, 0.2, 0.2, 1.0],
            "ambient colour × ambience; diffusion"
        );
        assert_eq!(
            u.specular,
            [0.125, 0.25, 0.375, 0.25],
            "metal-tinted; reflection"
        );
        assert_eq!(u.transparent, [1.0, 1.0, 1.0, 0.125]);
        assert_eq!(
            u.extra,
            [1.0, 1.0, 0.5, 0.75],
            "mesh colours on (no preset yet), metallicity, specularity, bump"
        );
        assert_eq!(u.model[3][0], 1.0);
        assert_eq!(u.shine[0], m.shading().shininess);
        assert_eq!(u.shine[1], 1.0, "carries the ground grid");
        assert_eq!(u.shine[2], 0.0, "not an infinite plane");
        assert_eq!(u.shine[3], m.shading().refraction);
        let plane = object_uniform(&Draw {
            infinite: true,
            ..d
        });
        assert_eq!(plane.shine[2], 1.0);
    }
}
