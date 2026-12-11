//! GPU kurulumu ve çizim katmanının ortak parçaları.

pub mod fishdraw;
pub mod renderer;
pub mod ui;

use bytemuck::{Pod, Zeroable};

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const SAMPLES: u32 = 4;
pub const SHADOW_SIZE: u32 = 2048;
pub const CAUSTIC_SIZE: u32 = 512;

pub const SH_COMMON: &str = include_str!("shaders/common.wgsl");
pub const SH_SCENE: &str = include_str!("shaders/scene.wgsl");
pub const SH_FISH: &str = include_str!("shaders/fish.wgsl");
pub const SH_ENV: &str = include_str!("shaders/env.wgsl");
pub const SH_CAUSTICS: &str = include_str!("shaders/caustics.wgsl");
pub const SH_BUBBLES: &str = include_str!("shaders/bubbles.wgsl");
pub const SH_POST: &str = include_str!("shaders/post.wgsl");
pub const SH_BLOOM: &str = include_str!("shaders/bloom.wgsl");
pub const SH_UI: &str = include_str!("shaders/ui.wgsl");

/// common.wgsl içindeki `Globals` ile birebir aynı düzen (400 bayt).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Globals {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub light_vp: [[f32; 4]; 4],
    pub cam_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_col: [f32; 4],
    pub amb_up: [f32; 4],
    pub amb_dn: [f32; 4],
    pub water_deep: [f32; 4],
    pub water_mid: [f32; 4],
    pub water_top: [f32; 4],
    pub screen: [f32; 4],
    pub misc: [f32; 4],
    pub absorb: [f32; 4],
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
}

pub struct Gpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Aygıt kaybolduysa (sürücü sıfırlandı, güncellendi) doğru olur; uygulama yeniden başlar.
    pub lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Ekran kartından gelen hataların sayısı. Her karede artıyorsa çizim bozulmuş demektir.
    pub errors: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

pub fn new_instance() -> wgpu::Instance {
    // Tanılama için `PC_AQUARIUM_BACKEND=dx12` ya da `vulkan` ile tek bir çizim arka ucu seçilebilir.
    let backends = match std::env::var("PC_AQUARIUM_BACKEND").unwrap_or_default().to_lowercase().as_str() {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
    };
    wgpu::Instance::new(&wgpu::InstanceDescriptor { backends, ..Default::default() })
}

impl Gpu {
    pub fn new(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>, low_power: bool) -> Result<Gpu, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: if low_power { wgpu::PowerPreference::LowPower } else { wgpu::PowerPreference::HighPerformance },
            force_fallback_adapter: false,
            compatible_surface: surface,
        }))
        .ok_or_else(|| crate::sys::tr("Uygun bir ekran kartı bulunamadı (DirectX 12 ya da Vulkan gerekli).", "No suitable graphics card was found (DirectX 12 or Vulkan is required).").to_string())?;
        let limits = wgpu::Limits::default().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pc-aquarium"),
                required_features: wgpu::Features::empty(),
                required_limits: limits,
                // Küçük bellek blokları: sürekli açık duran bir uygulama için ayak izi hızdan önemli.
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .map_err(|e| crate::text2!("Ekran kartı açılamadı: {}", "Could not open the graphics card: {}", e))?;
        let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            // Uygulama kapanırken aygıtın bırakılması da buraya düşer; o zaman kimse bakmaz.
            if !matches!(reason, wgpu::DeviceLostReason::Destroyed) {
                crate::note!("ekran kartı aygıtı kayboldu: {}", "graphics device lost: {}", message);
            }
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        // Varsayılan davranış hatada uygulamayı çökertmektir; duvar kâğıdı sessizce yok olmasın.
        // Hatalar sayılır (ilk birkaçı yazılır); sürekli gelirlerse uygulama yeniden başlar.
        let errors = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = errors.clone();
        device.on_uncaptured_error(Box::new(move |e| {
            if counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 3 {
                crate::note!("ekran kartı hatası: {}", "graphics error: {}", e);
            }
        }));
        Ok(Gpu { adapter, device, queue, lost, errors })
    }
}

pub fn shader(device: &wgpu::Device, label: &str, parts: &[&str]) -> wgpu::ShaderModule {
    let src = parts.join("\n");
    device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) })
}

/// Mip düzeyleri hazır verilen RGBA8 doku.
pub fn texture_rgba8(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, size: u32, srgb: bool, levels: &[Vec<u8>]) -> wgpu::Texture {
    let format = if srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (i, data) in levels.iter().enumerate() {
        let s = (size >> i).max(1);
        write_rgba8(queue, &tex, i as u32, 0, 0, s, s, data);
    }
    // Yükleme hemen gönderilip beklenir: ara bellekler bir sonraki doku için yeniden
    // kullanılır, bütün dokuların kopyası aynı anda bellekte birikmez.
    queue.submit(std::iter::empty());
    device.poll(wgpu::Maintain::Wait);
    tex
}

#[allow(clippy::too_many_arguments)]
pub fn write_rgba8(queue: &wgpu::Queue, tex: &wgpu::Texture, mip: u32, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

pub fn target_texture(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, samples: u32, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

pub fn view(tex: &wgpu::Texture) -> wgpu::TextureView {
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

pub struct PipeDesc<'a> {
    pub label: &'a str,
    pub layout: &'a wgpu::PipelineLayout,
    pub module: &'a wgpu::ShaderModule,
    pub vs: &'a str,
    pub fs: Option<&'a str>,
    pub buffers: &'a [wgpu::VertexBufferLayout<'a>],
    pub targets: &'a [Option<wgpu::ColorTargetState>],
    pub depth: Option<wgpu::DepthStencilState>,
    pub samples: u32,
    pub alpha_to_coverage: bool,
}

pub fn pipeline(device: &wgpu::Device, d: PipeDesc) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(d.label),
        layout: Some(d.layout),
        vertex: wgpu::VertexState { module: d.module, entry_point: Some(d.vs), compilation_options: Default::default(), buffers: d.buffers },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: d.depth,
        multisample: wgpu::MultisampleState { count: d.samples, mask: !0, alpha_to_coverage_enabled: d.alpha_to_coverage },
        fragment: d.fs.map(|fs| wgpu::FragmentState { module: d.module, entry_point: Some(fs), compilation_options: Default::default(), targets: d.targets }),
        multiview: None,
        cache: None,
    })
}

pub fn depth_state(write: bool, compare: wgpu::CompareFunction) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: write,
        depth_compare: compare,
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

pub fn shadow_depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: true,
        depth_compare: wgpu::CompareFunction::Less,
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.5, clamp: 0.0 },
    }
}

pub fn color_target(format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })
}

pub const ADDITIVE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
};

pub fn bgl_uniform(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

pub fn bgl_texture(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

pub fn bgl_depth(binding: u32, vis: wgpu::ShaderStages, multisampled: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled },
        count: None,
    }
}

pub fn bgl_sampler(binding: u32, vis: wgpu::ShaderStages, comparison: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Sampler(if comparison { wgpu::SamplerBindingType::Comparison } else { wgpu::SamplerBindingType::Filtering }),
        count: None,
    }
}

pub fn sampler(device: &wgpu::Device, label: &str, repeat: bool, aniso: u16) -> wgpu::Sampler {
    let mode = if repeat { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: mode,
        address_mode_v: mode,
        address_mode_w: mode,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: aniso,
        ..Default::default()
    })
}

/// Büyüyebilen, her karede baştan yazılan köşe/örnek arabelleği.
pub struct DynBuffer {
    pub buf: wgpu::Buffer,
    cap: u64,
    label: &'static str,
}

impl DynBuffer {
    pub fn new(device: &wgpu::Device, label: &'static str, bytes: u64) -> Self {
        let cap = bytes.max(256);
        DynBuffer { buf: Self::make(device, label, cap), cap, label }
    }

    fn make(device: &wgpu::Device, label: &str, cap: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if data.len() as u64 > self.cap {
            self.cap = (data.len() as u64).next_power_of_two();
            self.buf = Self::make(device, self.label, self.cap);
        }
        queue.write_buffer(&self.buf, 0, data);
    }
}
