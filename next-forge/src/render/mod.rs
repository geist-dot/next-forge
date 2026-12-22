mod scene;
use crate::desktop::Msg;
use iced::{Rectangle, mouse, widget::shader};
use iced_wgpu::wgpu::*;
pub use scene::Scene;
use std::sync::Arc;

pub struct Track<'a> {
    pub scene: &'a Scene,
    pub chosen: Option<usize>,
    pub camera: Camera,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Camera {
    pub begin: f64,
    pub fraction: f64,
}
impl Camera {
    pub fn fit() -> Self {
        Self {
            begin: 0.,
            fraction: 1.,
        }
    }
    fn zoom(&self, pos: f64, factor: f64, count: usize) -> Self {
        let fraction = (self.fraction * factor).clamp((6. / count.max(1) as f64).min(1.), 1.);
        Self {
            fraction,
            begin: (self.begin + pos * (self.fraction - fraction)).clamp(0., 1. - fraction),
        }
    }
}
#[derive(Default)]
pub struct Gesture {
    drag: Option<(f32, f64)>,
}
impl shader::Program<Msg> for Track<'_> {
    type State = Gesture;
    type Primitive = Batch;
    fn update(
        &self,
        state: &mut Gesture,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Msg>> {
        use mouse::{Button, Event::*, ScrollDelta};
        let iced::Event::Mouse(e) = event else {
            return None;
        };
        if matches!(e, ButtonReleased(Button::Left)) && !cursor.is_over(bounds) {
            state.drag = None;
        }
        let p = cursor.position_in(bounds)?;
        let f = (p.x / bounds.width) as f64;
        let msg = match e {
            WheelScrolled { delta } => {
                let dy = match delta {
                    ScrollDelta::Lines { y, .. } => *y,
                    ScrollDelta::Pixels { y, .. } => *y / 55.,
                };
                Msg::Camera(
                    self.camera
                        .zoom(f, 0.78f64.powf(dy as f64), self.scene.len()),
                )
            }
            ButtonPressed(Button::Left) => {
                state.drag = Some((p.x, self.camera.begin));
                return Some(shader::Action::capture());
            }
            CursorMoved { .. } => {
                let (x, start) = state.drag?;
                if (p.x - x).abs() < 3. {
                    return None;
                }
                let k = self.camera.fraction;
                Msg::Camera(Camera {
                    begin: (start + (x - p.x) as f64 / bounds.width as f64 * k).clamp(0., 1. - k),
                    fraction: k,
                })
            }
            ButtonReleased(Button::Left) => {
                let (x, _) = state.drag.take()?;
                if (p.x - x).abs() > 4. {
                    return None;
                }
                Msg::Pick(self.scene.nearest(
                    self.camera,
                    f,
                    (p.y / bounds.height * 5.) as usize,
                )?)
            }
            _ => return None,
        };
        Some(shader::Action::publish(msg).and_capture())
    }
    fn draw(&self, _: &Gesture, _: mouse::Cursor, b: Rectangle) -> Batch {
        Batch(
            self.scene
                .build(self.camera, b.width, b.height, self.chosen)
                .into(),
        )
    }
    fn mouse_interaction(&self, s: &Gesture, b: Rectangle, c: mouse::Cursor) -> mouse::Interaction {
        if s.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if c.is_over(b) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}
#[derive(Debug)]
pub struct Batch(Arc<[[f32; 12]]>);
pub struct Gpu {
    pipeline: RenderPipeline,
    buf: Buffer,
}
fn buffer(device: &Device, n: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("forge/instance-buffer"),
        size: n,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
impl Gpu {
    pub fn create(device: &Device, format: TextureFormat) -> Self {
        let module = device.create_shader_module(include_wgsl!("track.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("forge/track"),
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[VertexBufferLayout {
                    array_stride: 48,
                    step_mode: VertexStepMode::Instance,
                    attributes: &vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4],
                }],
            },
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        Self {
            pipeline,
            buf: buffer(device, 16384),
        }
    }
    pub fn upload(&mut self, d: &Device, q: &Queue, instances: &[[f32; 12]]) {
        let p = self;
        let bytes = bytemuck::cast_slice(instances);
        if bytes.len() as u64 > p.buf.size() {
            p.buf = buffer(d, bytes.len().next_power_of_two() as u64);
        }
        if !bytes.is_empty() {
            q.write_buffer(&p.buf, 0, bytes);
        }
    }
    pub fn draw_instances(&self, pass: &mut RenderPass<'_>, len: u32) {
        let p = self;
        pass.set_pipeline(&p.pipeline);
        pass.set_vertex_buffer(0, p.buf.slice(..));
        pass.draw(0..6, 0..len);
    }
}
impl shader::Pipeline for Gpu {
    fn new(d: &Device, _: &Queue, format: TextureFormat) -> Self {
        Self::create(d, format)
    }
}
impl shader::Primitive for Batch {
    type Pipeline = Gpu;
    fn prepare(&self, p: &mut Gpu, d: &Device, q: &Queue, _: &Rectangle, _: &shader::Viewport) {
        p.upload(d, q, self.0.as_ref());
    }
    fn draw(&self, p: &Gpu, pass: &mut RenderPass<'_>) -> bool {
        p.draw_instances(pass, self.0.len() as u32);
        true
    }
}

#[cfg(test)]
mod gpu_test;
