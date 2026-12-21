//! Native Metal compute for the photo editor. The renderer owns the device.
//! Only the editor's background worker submits and reads the adjusted pixels.
//! No PDF bytes, embedded fonts or document commands reach this pipeline.
use super::{Adjustments, RgbaImage};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;
use wgpu::util::DeviceExt;

const MAX_BYTES: usize = 64 << 20;
const SHADER: &str = r#"
struct Settings {
    size: vec2u,
    exposure: f32, contrast: f32,
    saturation: f32, offset: f32, denoise: f32, sharpen: f32,
    alpha: array<vec4u,64>,
}
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> s: Settings;

fn rgb8(c:u32) -> vec3f {
    return vec3f(vec3u(c,c>>8u,c>>16u)&vec3u(255u));
}
@compute @workgroup_size(16, 8)
fn adjust(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy>=s.size) {return;}
    let i=id.y*s.size.x+id.x;
    let c=src[i];
    let alpha=c>>24u;
    if alpha==0u {dst[i]=c;return;}
    var rgb=rgb8(c);
    if s.denoise>0.0 || s.sharpen>0.0 {
        var blur=vec4f(0.0);
        var weighted=vec4f(0.0);
        let lo=max(id.xy,vec2u(1u))-vec2u(1u);
        let hi=min(id.xy+vec2u(2u),s.size);
        for(var y=lo.y; y<hi.y; y++){
            for(var x=lo.x; x<hi.x; x++){
                let p=src[y*s.size.x+x];
                let neighbour=rgb8(p);
                let d=rgb-neighbour;
                let a=f32(p>>24u);
                let weight=a/(1.0+dot(d,d)/3600.0);
                blur+=vec4f(neighbour,1.0)*a;
                weighted+=vec4f(neighbour,1.0)*weight;
            }
        }
        rgb+=(weighted.rgb/weighted.a-rgb)*s.denoise*0.01;
        rgb+=(rgb-blur.rgb/blur.a)*s.sharpen*0.02;
    }
    let gray=vec3f(dot(rgb,vec3f(0.2126,0.7152,0.0722)));
    let v=gray+(rgb-gray)*s.saturation;
    let color=vec3u(clamp(floor(v*s.exposure*s.contrast+s.offset+0.5),vec3f(0.0),vec3f(255.0)));
    let a=s.alpha[alpha/4u][alpha%4u];
    dst[i]=color.x|(color.y<<8u)|(color.z<<16u)|(a<<24u);
}
"#;

struct Filters {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: OnceLock<Option<wgpu::ComputePipeline>>,
    busy: Mutex<()>,
}
static GPU: OnceLock<Filters> = OnceLock::new();

/// Called once with the already selected Metal device, never from PDFium.
pub fn install(device: &wgpu::Device, queue: &wgpu::Queue) {
    if device
        .features()
        .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
    {
        let _ = GPU.set(Filters::new(device, queue));
    }
}

/// Prepare once when opening a photo that can benefit from the filters.
/// The editor stays responsive even if the driver needs to compile the shader.
pub fn warm_up(width: u32, height: u32) {
    let Some(gpu) = GPU.get() else { return };
    let pixels = u64::from(width) * u64::from(height);
    if gpu.pipeline.get().is_some() || !(256 * 1024..=MAX_BYTES as u64 / 4).contains(&pixels) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("photo-metal".into())
        .spawn(move || {
            gpu.pipeline.get_or_init(|| gpu.compile());
        });
}

fn eligible(settings: Adjustments, pixels: usize) -> bool {
    let detailed = settings.sharpness > 0. || settings.denoise > 0.;
    let minimum = if detailed { 256 * 1024 } else { 1024 * 1024 };
    (minimum..=MAX_BYTES / 4).contains(&pixels)
}

pub(super) fn try_adjust(settings: Adjustments, src: &RgbaImage) -> Option<RgbaImage> {
    let pixels = (src.width() as usize).checked_mul(src.height() as usize)?;
    if !eligible(settings, pixels) || src.width().max(src.height()) > super::MAX_SIDE {
        return None;
    }
    GPU.get()?.apply(settings, src)
}

impl Filters {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline: OnceLock::new(),
            busy: Mutex::new(()),
        }
    }
    fn compile(&self) -> Option<wgpu::ComputePipeline> {
        let d = &self.device;
        d.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Studio PDF · Photo"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Studio PDF · Photo"),
            layout: None,
            module: &module,
            entry_point: Some("adjust"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(error) = pollster::block_on(d.pop_error_scope()) {
            eprintln!("Studio PDF · Metal: {error}");
            return None;
        }
        Some(pipeline)
    }
    fn apply(&self, v: Adjustments, src: &RgbaImage) -> Option<RgbaImage> {
        let _permit = self.busy.try_lock().ok()?;
        let (w, h) = src.dimensions();
        let size = u64::from(w).checked_mul(h.into())?.checked_mul(4)?;
        let d = &self.device;
        if size == 0
            || size > MAX_BYTES as u64
            || size > u64::from(d.limits().max_storage_buffer_binding_size)
            || size > d.limits().max_buffer_size
        {
            return None;
        }
        let pipeline = self.pipeline.get_or_init(|| self.compile()).as_ref()?;
        let contrast = 1. + v.contrast * 0.01;
        let mut values = [0u32; 264];
        values[..8].copy_from_slice(&[
            w,
            h,
            2_f32.powf(v.exposure).to_bits(),
            contrast.to_bits(),
            (1. + v.saturation * 0.01).to_bits(),
            (v.brightness * 1.275 + 127.5 * (1. - contrast)).to_bits(),
            v.denoise.to_bits(),
            v.sharpness.to_bits(),
        ]);
        // Match the exact CPU rounding even for partially transparent edges.
        for (i, a) in values[8..].iter_mut().enumerate() {
            *a = (i as f32 * v.opacity * 0.01).round() as u32;
        }
        let params = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            usage: wgpu::BufferUsages::UNIFORM,
            contents: bytemuck::cast_slice(&values),
        });
        let input = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            usage: wgpu::BufferUsages::STORAGE,
            contents: src.as_raw().get(..size as usize)?,
        });
        // On Metal use the storage buffer directly, without a staging copy.
        let output = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Studio PDF · RGBA"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(8), 1);
        }
        let index = self.queue.submit([encoder.finish()]);
        let slice = output.slice(..);
        let (send, recv) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = send.send(res);
        });
        d.poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: Some(Duration::from_secs(3)),
        })
        .ok()?;
        recv.recv_timeout(Duration::from_millis(100)).ok()?.ok()?;
        let result = slice.get_mapped_range().to_vec();
        output.unmap();
        RgbaImage::from_raw(w, h, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_and_oversized_photos_never_use_compute() {
        let plain = Adjustments::default();
        let detailed = Adjustments {
            denoise: 15.,
            ..plain
        };
        assert!(!eligible(plain, 48 * 48));
        assert!(!eligible(detailed, 256 * 256));
        assert!(eligible(detailed, 1024 * 800));
        assert!(!eligible(detailed, MAX_BYTES / 4 + 1));
        assert!(!eligible(plain, usize::MAX));
    }
    #[test]
    fn metal_matches_cpu_including_alpha_and_irregular_edges() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            assert!(std::env::var_os("STUDIO_TEST_REQUIRE_METAL").is_none());
            return;
        };
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: wgpu::Features::MAPPABLE_PRIMARY_BUFFERS,
                ..Default::default()
            }))
        else {
            assert!(std::env::var_os("STUDIO_TEST_REQUIRE_METAL").is_none());
            return;
        };
        let filters = Filters::new(&device, &queue);
        let hardware = adapter.get_info();
        assert_eq!(hardware.backend, wgpu::Backend::Metal);
        eprintln!("Metal: {}", hardware.name);
        let bench = std::env::var_os("STUDIO_TEST_METAL_TIMING").is_some();
        let mut sizes = vec![(1, 19), (131, 67), (593, 531)];
        if bench {
            sizes.extend([(880, 660), (1920, 1080), (3200, 2400)]);
        }
        for (w, h) in sizes {
            let src = RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([
                    (x * y) as u8,
                    (x + 3 * y) as u8,
                    (19 * x + 17 * y) as u8,
                    (x + y) as u8,
                ])
            });
            for detailed in [false, true] {
                let values = Adjustments {
                    contrast: -7.,
                    exposure: 0.31,
                    saturation: 22.,
                    brightness: 6.,
                    opacity: 50.,
                    sharpness: if detailed { 67. } else { 0. },
                    denoise: if detailed { 32. } else { 0. },
                };
                let mut cpu = Vec::new();
                let mut gpu = Vec::new();
                for run in 0..if bench && w >= 880 { 4 } else { 1 } {
                    let t = std::time::Instant::now();
                    let reference = values.apply_cpu(&src);
                    cpu.push(t.elapsed().as_micros());
                    let t = std::time::Instant::now();
                    let result = filters.apply(values, &src).expect("Metal failed");
                    gpu.push(t.elapsed().as_micros());
                    if run == 0 {
                        for ((a, b), c) in reference.pixels().zip(result.pixels()).zip(src.pixels())
                        {
                            assert_eq!(a[3], b[3]);
                            if c[3] == 0 {
                                assert_eq!(c, b);
                            }
                            for k in 0..3 {
                                assert!(a[k].abs_diff(b[k]) <= 1, "{a:?} {b:?}");
                            }
                        }
                    }
                }
                if bench {
                    eprintln!("photo {w}x{h} detailed={detailed} CPU {cpu:?} Metal {gpu:?} µs");
                }
            }
        }
    }
}
