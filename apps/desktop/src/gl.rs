//! Window with an OpenGL context, created and destroyed on demand (ADR-0006).
//!
//! One of two modules of the workspace that use `unsafe` (with `platform.rs`):
//! creating a GL context and surface and loading GL functions are FFI calls (eframe
//! does the same internally).
//! Each block states what it relies on.

#![allow(unsafe_code)]

use std::ffi::CString;
use std::num::NonZeroU32;

use anyhow::Context as _;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::PossiblyCurrentContext;
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentGlContext as _};
use glutin::display::{GetGlDisplay as _, GlDisplay as _};
use glutin::surface::{
    GlSurface as _, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface,
};
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasWindowHandle as _;
use winit::window::{Window, WindowAttributes};

pub struct GlWindow {
    // Field order is drop order: surface and context before the window they use.
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    pub window: Window,
}

impl GlWindow {
    /// Creates the window (hidden until [`Window::set_visible`]) and a current GL
    /// context, and loads the GL functions.
    pub fn new(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
    ) -> anyhow::Result<(Self, glow::Context)> {
        let template = ConfigTemplateBuilder::new()
            .prefer_hardware_accelerated(None)
            .with_depth_size(0)
            .with_stencil_size(0)
            .with_transparency(false);
        let (window, config) = glutin_winit::DisplayBuilder::new()
            .with_preference(glutin_winit::ApiPreference::FallbackEgl)
            .with_window_attributes(Some(attributes.clone()))
            .build(event_loop, template, |mut configs| {
                configs.next().expect("at least one GL config")
            })
            .map_err(|e| anyhow::anyhow!("no OpenGL configuration: {e}"))?;
        let display = config.display();
        let window = match window {
            Some(w) => w,
            None => glutin_winit::finalize_window(event_loop, attributes, &config)
                .context("cannot create window")?,
        };
        let raw = window.window_handle().context("window handle")?.as_raw();

        let core = ContextAttributesBuilder::new().build(Some(raw));
        let gles = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(Some(raw));
        // SAFETY: `raw` is the handle of `window`, which outlives the context: both
        // are owned by the returned `GlWindow`, whose field order drops the context
        // first.
        let not_current = unsafe {
            display
                .create_context(&config, &core)
                .or_else(|_| display.create_context(&config, &gles))
        }
        .context("cannot create OpenGL context")?;

        let (w, h): (u32, u32) = window.inner_size().into();
        let surface_attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw,
            NonZeroU32::new(w).unwrap_or(NonZeroU32::MIN),
            NonZeroU32::new(h).unwrap_or(NonZeroU32::MIN),
        );
        // SAFETY: as above, the surface is dropped before `window`.
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes) }
            .context("cannot create OpenGL surface")?;
        let context = not_current
            .make_current(&surface)
            .context("cannot make OpenGL context current")?;
        // No vsync: the window only paints on input or state changes, so there is no
        // animation to tear, and some drivers (NVIDIA) busy-wait for the vertical
        // blank inside SwapBuffers, costing CPU on every frame (ADR-0006).
        let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);

        // SAFETY: the context is current on this thread, and the loader returns
        // function pointers of that context's display.
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                let name = CString::new(name).expect("GL function names have no NUL");
                display.get_proc_address(&name)
            })
        };
        Ok((
            Self {
                surface,
                context,
                window,
            },
            gl,
        ))
    }

    pub fn resize(&self, size: winit::dpi::PhysicalSize<u32>) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            self.surface.resize(&self.context, w, h);
        }
    }

    pub fn swap_buffers(&self) -> anyhow::Result<()> {
        self.surface
            .swap_buffers(&self.context)
            .context("swap buffers")
    }
}
