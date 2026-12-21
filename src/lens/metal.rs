//! Liquid Glass on the same Metal device as the egui meshes. One instance
//! upload for the entire frame. No framebuffer readback or per-button texture.
use super::{parse_filter, shader::GLASS, turbulence, Params, Surface, FILTER, MAP};
use eframe::{
    egui::{self, Rect, TextureId},
    egui_wgpu::{self, RenderState},
};
use std::cell::RefCell;

const STRIDE: u64 = 7 * 16;
type Instance = [[f32; 4]; 7];

struct Paper {
    rect: Rect,
    angle: u8,
    id: TextureId,
}
#[derive(Default)]
struct Scene {
    enabled: bool,
    header: Option<(Rect, Params)>,
    shapes: Vec<(Rect, Params)>,
    pages: Vec<Paper>,
}
thread_local! {static SCENE:RefCell<Scene>=RefCell::default();}

struct Renderer {
    pipeline: wgpu::RenderPipeline,
    noise: wgpu::TextureView,
    sampler: wgpu::Sampler,
    field: wgpu::BindGroup,
    scale: f32,
    buffer: wgpu::Buffer,
    data: Vec<Instance>,
    slots: Vec<Option<usize>>,
    pages: Vec<(TextureId, wgpu::BindGroup)>,
}
struct Pipeline(Option<Renderer>);

fn buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Studio PDF · Glass"),
        size: STRIDE * count as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    noise: &wgpu::TextureView,
    page: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(noise),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(page),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

impl Renderer {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Option<Self> {
        let filter = parse_filter(FILTER)?;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Studio PDF · Liquid Glass"),
            source: wgpu::ShaderSource::Wgsl(GLASS.into()),
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 6 => Float32x4
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Studio PDF · Liquid Glass"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: STRIDE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            eprintln!("Studio PDF · Liquid Glass: {error}");
            return None;
        }
        let size = wgpu::Extent3d {
            width: MAP as u32,
            height: MAP as u32,
            depth_or_array_layers: 1,
        };
        let noise = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Studio PDF · feTurbulence"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let data = turbulence::fractal_map(MAP, filter.frequency, filter.octaves, filter.seed);
        queue.write_texture(
            noise.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * MAP as u32),
                rows_per_image: None,
            },
            size,
        );
        let noise = noise.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let field = bind(device, &pipeline, &noise, &noise, &sampler);
        Some(Self {
            pipeline,
            noise,
            sampler,
            field,
            scale: filter.scale,
            buffer: buffer(device, 128),
            data: Vec::new(),
            slots: Vec::new(),
            pages: Vec::new(),
        })
    }
    fn upload(&mut self, frame: &Scene, state: &RenderState, egui: &egui_wgpu::Renderer, pp: f32) {
        self.pages.clear();
        self.data.clear();
        self.slots.clear();
        let pixels = |r: Rect| [r.left() * pp, r.top() * pp, r.width() * pp, r.height() * pp];
        let dye = |p: Params| {
            let [r, g, b, _] = p.color.to_srgba_unmultiplied();
            [r as f32 / 255., g as f32 / 255., b as f32 / 255., p.radius]
        };
        for &(rect, p) in &frame.shapes {
            let mut slot = None;
            let mut source = [0., 0., 1., 1.];
            let mut tint = [0.; 4];
            let mut mode = 0.;
            if p.chrome {
                if let Some((r, header)) = frame.header {
                    source = pixels(r);
                    tint = dye(header);
                    mode = -1.;
                }
            } else if let Some(page) = frame
                .pages
                .iter()
                .filter(|page| page.rect.intersects(rect))
                .max_by(|a, b| {
                    a.rect
                        .intersect(rect)
                        .area()
                        .total_cmp(&b.rect.intersect(rect).area())
                })
            {
                // Only sample a texture actually visible in this frame. A
                // newly uploaded page will be available on the following paint.
                if let Some(tex) = egui.texture(&page.id).and_then(|t| t.texture.as_ref()) {
                    slot = Some(
                        self.pages
                            .iter()
                            .position(|(id, _)| *id == page.id)
                            .unwrap_or_else(|| {
                                let group = bind(
                                    &state.device,
                                    &self.pipeline,
                                    &self.noise,
                                    &tex.create_view(&Default::default()),
                                    &self.sampler,
                                );
                                self.pages.push((page.id, group));
                                self.pages.len() - 1
                            }),
                    );
                    source = pixels(page.rect);
                    tint[3] = f32::from(page.angle);
                    mode = 1.;
                }
            }
            let v = p.settings;
            self.data.push([
                pixels(rect),
                source,
                dye(p),
                [v.light, v.refraction, v.depth, v.dispersion],
                [v.frost, v.splay, pp, self.scale],
                [p.kind as u8 as f32, f32::from(p.dark), p.tint, mode],
                tint,
            ]);
            self.slots.push(slot);
        }
        if !self.data.is_empty() {
            if self.buffer.size() < STRIDE * self.data.len() as u64 {
                self.buffer = buffer(&state.device, self.data.len().next_power_of_two());
            }
            state
                .queue
                .write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.data));
        }
    }
}

struct Shape(usize);
impl egui_wgpu::CallbackTrait for Shape {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(Pipeline(Some(r))) = resources.get::<Pipeline>() else {
            return;
        };
        let Some(slot) = r.slots.get(self.0) else {
            return;
        };
        let bg = slot.map_or(&r.field, |i| &r.pages[i].1);
        let start = STRIDE * self.0 as u64;
        pass.set_pipeline(&r.pipeline);
        pass.set_bind_group(0, bg, &[]);
        pass.set_vertex_buffer(0, r.buffer.slice(start..start + STRIDE));
        pass.draw(0..3, 0..1);
    }
}

pub(super) fn available() -> bool {
    SCENE.with_borrow(|f| f.enabled)
}
pub(crate) fn page(rect: Rect, id: TextureId, angle: u8) {
    SCENE.with_borrow_mut(|f| {
        if f.enabled && rect.is_positive() && f.pages.len() < 32 {
            f.pages.push(Paper { rect, id, angle });
        }
    });
}
pub(super) fn shape(rect: Rect, p: Params) -> egui::Shape {
    SCENE.with_borrow_mut(|f| {
        if p.kind == Surface::Toolbar {
            f.header = Some((rect, p));
        }
        let index = f.shapes.len();
        f.shapes.push((rect, p));
        egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(rect, Shape(index)))
    })
}

pub(crate) fn begin(state: &RenderState, glass: bool) {
    let mut egui = state.renderer.write();
    let resources = &mut egui.callback_resources;
    if glass && resources.get::<Pipeline>().is_none() {
        resources.insert(Pipeline(Renderer::new(
            &state.device,
            &state.queue,
            state.target_format,
        )));
    }
    let enabled = glass && matches!(resources.get::<Pipeline>(), Some(Pipeline(Some(_))));
    if !enabled {
        if let Some(Pipeline(Some(r))) = resources.get_mut::<Pipeline>() {
            r.pages.clear();
        }
    }
    SCENE.with_borrow_mut(|f| {
        f.enabled = enabled;
        f.header = None;
        f.shapes.clear();
        f.pages.clear();
    });
}

pub(crate) fn finish(state: &RenderState, pp: f32) {
    SCENE.with_borrow_mut(|f| {
        if !f.enabled {
            return;
        }
        let mut egui = state.renderer.write();
        if let Some(Pipeline(Some(mut r))) = egui.callback_resources.remove::<Pipeline>() {
            r.upload(f, state, &egui, pp);
            egui.callback_resources.insert(Pipeline(Some(r)));
        }
        f.enabled = false;
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn pipelines_compile_for_bgra_surface_and_capture_target() {
        if let Some(setup) = crate::metal::device() {
            for format in [
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureFormat::Rgba8Unorm,
            ] {
                assert!(super::Renderer::new(&setup.device, &setup.queue, format).is_some());
            }
        }
    }
}
