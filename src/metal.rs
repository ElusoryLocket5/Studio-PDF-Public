//! Select the native Metal device before handing the window to eframe.
//! Never change the document, editor state, or menu tree to change renderer.
use eframe::{
    egui,
    egui_wgpu::{self, WgpuSetupExisting},
    Renderer,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(super) fn device() -> Option<WgpuSetupExisting> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .ok()?;
    let info = adapter.get_info();
    if info.backend != wgpu::Backend::Metal || info.device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    let required_features = adapter.features() & wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Studio PDF"),
        required_features,
        ..Default::default()
    }))
    .ok()?;
    Some(WgpuSetupExisting {
        instance,
        adapter,
        device,
        queue,
    })
}

pub(super) fn configure(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    if std::env::var_os("STUDIO_PDF_OPENGL").as_deref() != Some(std::ffi::OsStr::new("1")) {
        if let Some(setup) = device() {
            options.renderer = Renderer::Wgpu;
            options.wgpu_options.wgpu_setup = setup.into();
            options.wgpu_options.present_mode = wgpu::PresentMode::Fifo;
            options.wgpu_options.desired_maximum_frame_latency = Some(2);
        }
    }
    options
}

pub(super) fn init(cc: &eframe::CreationContext<'_>) {
    if std::env::var_os("STUDIO_TEST_SCREENSHOTS").is_some() {
        if let Some(state) = cc.wgpu_render_state.as_ref() {
            let adapter = state.adapter.get_info();
            eprintln!(
                "Studio PDF · {:?} · {} · {:?}",
                adapter.backend, adapter.name, state.target_format
            );
        } else {
            eprintln!("Studio PDF · OpenGL");
        }
    }
    if let Some(state) = cc.wgpu_render_state.as_ref() {
        cc.egui_ctx
            .data_mut(|d| d.insert_temp(egui::Id::new("studio-metal"), true));
        studio_pdf::photo::metal::install(&state.device, &state.queue);
    }
}
pub(super) fn active(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::new("studio-metal"))
            .unwrap_or(false)
    })
}

// A recovery receipt must survive a skipped or cancelled paint. Acknowledging
// on prepare/update alone would retire the old session before a real draw.
pub(super) struct Acknowledge(pub Arc<AtomicBool>, pub egui::Context);
impl egui_wgpu::CallbackTrait for Acknowledge {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        _: &mut wgpu::RenderPass<'static>,
        _: &egui_wgpu::CallbackResources,
    ) {
        self.0.store(true, Ordering::Release);
        self.1.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metal_draw_acknowledges_only_a_real_recovery_frame() {
        let Some(setup) = device() else { return };
        let device = &setup.device;
        let ctx = egui::Context::default();
        let painted = Arc::new(AtomicBool::new(false));
        let callback = egui_wgpu::Callback::new_paint_callback(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(16.)),
            Acknowledge(painted.clone(), ctx),
        );
        let jobs = [egui::ClippedPrimitive {
            clip_rect: callback.rect,
            primitive: egui::epaint::Primitive::Callback(callback),
        }];
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [16, 16],
            pixels_per_point: 1.,
        };
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let mut renderer = egui_wgpu::Renderer::new(device, format, Default::default());
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        let _ = renderer.update_buffers(device, &setup.queue, &mut encoder, &jobs, &screen);
        assert!(!painted.load(Ordering::Acquire));
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Default::default(),
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            renderer.render(&mut pass, &jobs, &screen);
        }
        setup.queue.submit([encoder.finish()]);
        assert!(painted.load(Ordering::Acquire));
    }
}
