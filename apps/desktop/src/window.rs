//! The window: egui's input and layout, our own drawing, pixels handed to the system
//! (ADR-0016). Exists only while the window is open.

use std::num::NonZeroU32;
use std::rc::Rc;

use egui::ViewportId;
use softbuffer::{Context, Surface};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

use crate::raster::{Painter, Target};
use crate::{motion, platform, theme};

/// Width of the glyph atlas. It grows downwards as needed, and TeamSay's few sizes and
/// weights fill only a small one.
const ATLAS_SIDE: usize = 1024;

pub struct Gui {
    pub ctx: egui::Context,
    pub window: Rc<Window>,
    input: egui_winit::State,
    painter: Painter,
    surface: Surface<Rc<Window>, Rc<Window>>,
}

fn error(what: &str) -> impl Fn(softbuffer::SoftBufferError) -> anyhow::Error {
    move |e| anyhow::anyhow!("{what}: {e}")
}

impl Gui {
    pub fn new(event_loop: &ActiveEventLoop, attributes: WindowAttributes) -> anyhow::Result<Self> {
        let window = Rc::new(event_loop.create_window(attributes)?);
        let system = Context::new(Rc::clone(&window)).map_err(error("window system"))?;
        let surface =
            Surface::new(&system, Rc::clone(&window)).map_err(error("window contents"))?;
        let ctx = egui::Context::default();
        theme::install(&ctx);
        motion::set_calm(&ctx, platform::calm());
        let input = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            None,
            Some(ATLAS_SIDE),
        );
        Ok(Self {
            ctx,
            window,
            input,
            painter: Painter::default(),
            surface,
        })
    }

    /// Whether the event calls for a new frame.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        self.input.on_window_event(&self.window, event).repaint
    }

    pub fn paint(&mut self, ui: impl FnMut(&mut egui::Ui)) -> anyhow::Result<()> {
        let input = self.input.take_egui_input(&self.window);
        let out = self.ctx.run_ui(input, ui);
        self.input
            .handle_platform_output(&self.window, out.platform_output);
        let scale = out.pixels_per_point;
        let shapes = self.ctx.tessellate(out.shapes, scale);
        // Textures freed by this frame are not used by it.
        self.painter.update(out.textures_delta);

        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(()); // minimized
        };
        self.surface.resize(w, h).map_err(error("resize"))?;
        let mut pixels = self.surface.buffer_mut().map_err(error("draw"))?;
        // Not on macOS, where every frame has a buffer of its own.
        let kept = pixels.age() == 1;
        let mut target = Target {
            pixels: &mut pixels,
            width: size.width as usize,
            height: size.height as usize,
        };
        self.painter
            .paint(&mut target, scale, &shapes, theme::c::BG, kept);
        self.window.pre_present_notify();
        pixels.present().map_err(error("show"))
    }
}
