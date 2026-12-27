//! Both decks and their moving markers share one Metal drawable. GPUI
//! composites its labels and other views above the opaque AppKit view.

use alloc::{rc::Rc, sync::Arc};
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};
use gpui::{Bounds, Context, NativeView, Pixels, Window};
use wgpu::{CurrentSurfaceTexture, TextureFormat};

use super::{
    HALF_WINDOW, Lane,
    mesh::{MeshLane, MeshView},
};
use crate::ui::Performance;

#[derive(Default)]
pub(super) struct State {
    started: bool,
    active: Option<Host>,
}

#[derive(Clone)]
pub(super) struct Host {
    pub(super) view: NativeView,
    gpu: Rc<RefCell<Renderer>>,
}

impl State {
    pub(super) fn get(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Performance>,
    ) -> Option<Host> {
        if !self.started {
            self.started = true;
            let instance = wgpu::Instance::default();
            match wavegraph_dj::attach_metal_surface(&instance, window, cx) {
                Ok((view, surface)) => {
                    let task = cx
                        .background_executor()
                        .spawn(Renderer::new(instance, surface));
                    cx.spawn(async move |rack, cx| match task.await {
                        Ok(renderer) if !renderer.disabled.load(Ordering::Relaxed) => {
                            _ = rack.update(cx, |rack, cx| {
                                tracing::info!(
                                    "using the Metal triangle mesh for scrolling waveforms"
                                );
                                rack.waveforms.native.active = Some(Host {
                                    view,
                                    gpu: Rc::new(RefCell::new(renderer)),
                                });
                                cx.notify();
                            });
                        }
                        Ok(_) => {}
                        Err(error) => tracing::warn!(%error, "using cached waveform images"),
                    })
                    .detach();
                }
                Err(error) => tracing::warn!(%error, "could not attach the Metal waveform surface"),
            }
        }
        if self
            .active
            .as_ref()
            .is_some_and(|host| host.gpu.borrow().disabled.load(Ordering::Relaxed))
        {
            self.active = None;
        }
        self.active.clone()
    }
}

impl Host {
    pub(super) fn paint(
        &self,
        lanes: &[Lane; 2],
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> bool {
        let mut gpu = self.gpu.borrow_mut();
        match gpu.draw(lanes, bounds, window.scale_factor()) {
            Some(ready) => {
                gpu.retry = true;
                if !ready {
                    window.request_animation_frame();
                }
                true
            }
            None => {
                // One retry lets a paused deck recover from a transient miss.
                // A persistently hidden window stays idle until its next event.
                if core::mem::take(&mut gpu.retry) && !gpu.disabled.load(Ordering::Relaxed) {
                    window.request_animation_frame();
                }
                false
            }
        }
    }
}

struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    lanes: [MeshLane; 2],
    grid: wgpu::RenderPipeline,
    rectangles: wgpu::Buffer,
    uploaded: Vec<[u8; 20]>,
    next_rects: Vec<[u8; 20]>,
    size: Option<(u32, u32, f32)>,
    msaa: Option<wgpu::TextureView>,
    samples: u32,
    disabled: Arc<AtomicBool>,
    retry: bool,
}

impl Renderer {
    async fn new(
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(|e| e.to_string())?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("incompatible surface")?;
        // Both the palette and GPUI's RGB constants are display-encoded bytes.
        let format = TextureFormat::Bgra8Unorm;
        let caps = surface.get_capabilities(&adapter);
        if !caps.formats.contains(&format) {
            return Err("Metal surface does not support BGRA8".into());
        }
        config.format = format;
        // GPUI already schedules our paint at its display refresh. Avoid
        // waiting on a second independent vsync for the embedded surface.
        if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
            config.present_mode = wgpu::PresentMode::Immediate;
        }
        let disabled = Arc::new(AtomicBool::new(false));
        let failed = disabled.clone();
        // A validation or allocation failure belongs to this optional
        // display. Keep the deck running on the existing GPUI renderer.
        device.on_uncaptured_error(Arc::new(move |error| {
            if !failed.swap(true, Ordering::Relaxed) {
                tracing::warn!(%error, "waveform GPU error, using cached strips");
            }
        }));
        let lost = disabled.clone();
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed && !lost.swap(true, Ordering::Relaxed) {
                tracing::warn!(?reason, %message, "waveform GPU device lost, using cached strips");
            }
        });
        let samples = if adapter
            .get_texture_format_features(format)
            .flags
            .sample_count_supported(4)
        {
            4
        } else {
            1
        };
        let lanes = core::array::from_fn(|_| MeshLane::new(&device, format, samples));
        let shader = device.create_shader_module(wgpu::include_wgsl!("grid.wgsl"));
        let grid = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Waveform grid and cues"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4],
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multiview_mask: None,
            cache: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
        });
        // Two lane backgrounds with eight lines each, two transient flags,
        // sixteen two-rectangle cue flags, and the center playhead fit in 64.
        let rectangles = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Waveform grid and cues"),
            size: 64 * 20,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            surface,
            device,
            queue,
            config,
            lanes,
            grid,
            rectangles,
            uploaded: Vec::with_capacity(64),
            next_rects: Vec::with_capacity(64),
            retry: true,
            size: None,
            msaa: None,
            samples,
            disabled,
        })
    }

    fn resize(&mut self, width: u32, height: u32, scale: f32) {
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.msaa = (self.samples > 1).then(|| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("Waveform antialiasing"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    dimension: wgpu::TextureDimension::D2,
                    mip_level_count: 1,
                    sample_count: self.samples,
                    format: self.config.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
        self.size = Some((width, height, scale));
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The caller verifies nonempty drawable bounds."
    )]
    fn prepare_rects(&mut self, lanes: &[Lane; 2], bounds: Bounds<Pixels>) -> (u32, u32) {
        let rects = &mut self.next_rects;
        rects.clear();
        let encode = |r: Bounds<Pixels>, rgb: u32| {
            let x = |p| 2. * f32::from(p - bounds.left()) / f32::from(bounds.size.width) - 1.;
            let y = |p| 1. - 2. * f32::from(p - bounds.top()) / f32::from(bounds.size.height);
            let mut instance = [0_u8; 20];
            let coords = [x(r.left()), y(r.top()), x(r.right()), y(r.bottom())];
            instance[..16].copy_from_slice(coords.map(f32::to_le_bytes).as_flattened());
            let [_, red, green, blue] = rgb.to_be_bytes();
            instance[16..].copy_from_slice(&[red, green, blue, 255]);
            instance
        };
        for i in 0..2 {
            super::backdrop(super::lane_bounds(bounds, i), i, |r, color| {
                rects.push(encode(r, color))
            });
        }
        let grid_len = u32::try_from(rects.len()).expect("two grids");
        super::overlay(lanes, bounds, |r, color| rects.push(encode(r, color)));
        let count = u32::try_from(rects.len()).expect("bounded cue slots");
        if self.uploaded != *rects {
            self.queue
                .write_buffer(&self.rectangles, 0, rects.as_flattened());
            core::mem::swap(rects, &mut self.uploaded);
        }
        (grid_len, count)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "Clip the two device-pixel viewports to the validated drawable extent."
    )]
    fn draw(&mut self, lanes: &[Lane; 2], bounds: Bounds<Pixels>, scale: f32) -> Option<bool> {
        let width = (f32::from(bounds.size.width) * scale).round() as u32;
        let height = (f32::from(bounds.size.height) * scale).round() as u32;
        let limit = self.device.limits().max_texture_dimension_2d;
        if self.disabled.load(Ordering::Relaxed)
            || width == 0
            || height < 2
            || width.max(height) > limit
        {
            return None;
        }
        if self.size != Some((width, height, scale)) {
            self.resize(width, height, scale);
        }
        let texture = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(texture) => texture,
            CurrentSurfaceTexture::Suboptimal(texture) => {
                self.size = None;
                texture
            }
            CurrentSurfaceTexture::Outdated => {
                self.size = None;
                return None;
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return None,
            CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Validation => {
                if !self.disabled.swap(true, Ordering::Relaxed) {
                    tracing::warn!("Metal waveform surface lost, using cached strips");
                }
                return None;
            }
        };
        let mut ready = true;
        for (mesh, source) in self.lanes.iter_mut().zip(lanes) {
            ready &= mesh.prepare(
                &self.device,
                &self.queue,
                source.waveform.as_ref(),
                MeshView {
                    frame: source.frame,
                    frames: source.frames,
                    span: source.pitch.source_frames(2 * HALF_WINDOW),
                    width,
                    gain: source.gain,
                    deck_color: wavegraph_dj_core::WAVEFORM_FALLBACK,
                },
            );
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let (grid_len, count) = self.prepare_rects(lanes, bounds);
        let target = texture.texture.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Stacked waveforms"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.msaa.as_ref().unwrap_or(&target),
                    resolve_target: self.msaa.as_ref().map(|_| &target),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: if self.msaa.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.grid);
            pass.set_vertex_buffer(0, self.rectangles.slice(..));
            pass.draw(0..4, 0..grid_len);
            let split = height / 2;
            for (mesh, (top, rows)) in self.lanes.iter().zip([(0, split), (split, height - split)])
            {
                pass.set_scissor_rect(0, top, width, rows);
                pass.set_viewport(0., top as f32, width as f32, rows as f32, 0., 1.);
                mesh.draw(&mut pass);
            }
            pass.set_viewport(0., 0., width as f32, height as f32, 0., 1.);
            pass.set_scissor_rect(0, 0, width, height);
            pass.set_pipeline(&self.grid);
            pass.set_vertex_buffer(0, self.rectangles.slice(..));
            pass.draw(0..4, grid_len..count);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(texture);
        Some(ready)
    }
}
