//! Copies the finished picture into a shared texture, on the graphics chip and without waiting.

use crate::gl::{self, Gl};
use crate::shared::Textures;
use cliper_hook_link::{Block, Reason, SLOTS};
use std::mem::ManuallyDrop;
use std::sync::atomic::Ordering::Relaxed;
use windows::core::Interface;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::OpenGL::HGLRC;

const WRITE_ONLY: u32 = 2;

/// The shared textures as OpenGL sees them, tied to one context of the game.
pub struct Copier {
    gl: Gl,
    pub dc: HDC,
    pub context: HGLRC,
    interop: HANDLE,
    objects: [HANDLE; SLOTS],
    names: [u32; SLOTS],
    framebuffers: [u32; SLOTS],
    smooth: Option<Smooth>,
    pub textures: Textures,
    pub generation: u32,
}

// Only ever used by whoever holds the lock in `render`.
unsafe impl Send for Copier {}

/// A game window with built-in edge smoothing has several samples per pixel. Those have to be merged
/// first, because a copy cannot merge and turn the picture over at once.
struct Smooth {
    framebuffer: u32,
    renderbuffer: u32,
}

/// The settings of the game that a copy changes.
struct Before {
    read: i32,
    draw: i32,
    read_buffer: i32,
    scissor: bool,
    srgb: bool,
}

impl Before {
    /// Remembers them and sets up what a plain copy from the finished picture needs.
    unsafe fn save(gl: &Gl) -> Before {
        let (read, draw) = (gl.integer(gl::READ_FRAMEBUFFER_BINDING), gl.integer(gl::DRAW_FRAMEBUFFER_BINDING));
        let (scissor, srgb) = ((gl.is_enabled)(gl::SCISSOR_TEST) != 0, (gl.is_enabled)(gl::FRAMEBUFFER_SRGB) != 0);
        (gl.bind_framebuffer)(gl::READ_FRAMEBUFFER, 0);
        let read_buffer = gl.integer(gl::READ_BUFFER);
        if read_buffer as u32 != gl::BACK {
            (gl.read_buffer)(gl::BACK);
        }
        if scissor {
            (gl.disable)(gl::SCISSOR_TEST);
        }
        if srgb {
            (gl.disable)(gl::FRAMEBUFFER_SRGB);
        }
        Before { read, draw, read_buffer, scissor, srgb }
    }

    unsafe fn restore(self, gl: &Gl) {
        (gl.bind_framebuffer)(gl::READ_FRAMEBUFFER, 0);
        if self.read_buffer as u32 != gl::BACK {
            (gl.read_buffer)(self.read_buffer as u32);
        }
        (gl.bind_framebuffer)(gl::READ_FRAMEBUFFER, self.read as u32);
        (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, self.draw as u32);
        if self.scissor {
            (gl.enable)(gl::SCISSOR_TEST);
        }
        if self.srgb {
            (gl.enable)(gl::FRAMEBUFFER_SRGB);
        }
    }
}

impl Copier {
    /// Needs the game's context to be current, and makes a first copy to see whether it works.
    pub unsafe fn new(gl: Gl, (dc, context): (HDC, HGLRC), textures: Textures) -> Result<Copier, Reason> {
        let interop = (gl.open_device)(textures.device.raw.as_raw());
        if interop.is_invalid() || fails!("open") {
            return Err(Reason::NoInterop);
        }
        let mut c = Copier {
            gl,
            dc,
            context,
            interop,
            objects: [HANDLE::default(); SLOTS],
            names: [0; SLOTS],
            framebuffers: [0; SLOTS],
            smooth: None,
            textures,
            generation: 0,
        };
        // An error of the game from before must not be taken for ours.
        for _ in 0..8 {
            if (c.gl.get_error)() == 0 {
                break;
            }
        }
        match c.connect() {
            Ok(()) => Ok(c),
            Err(e) => {
                c.free();
                Err(e)
            }
        }
    }

    unsafe fn connect(&mut self) -> Result<(), Reason> {
        let gl = &self.gl;
        (gl.gen_textures)(SLOTS as i32, self.names.as_mut_ptr());
        (gl.gen_framebuffers)(SLOTS as i32, self.framebuffers.as_mut_ptr());
        for i in 0..SLOTS {
            self.objects[i] = (gl.register)(self.interop, self.textures.list[i].as_raw(), self.names[i], gl::TEXTURE_2D, WRITE_ONLY);
            if self.objects[i].is_invalid() || fails!("register") {
                return Err(Reason::NoInterop);
            }
        }
        let before = Before::save(gl);
        (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, 0);
        if gl.integer(gl::SAMPLE_BUFFERS) > 0 {
            self.smooth = Some(Smooth::new(gl, self.textures.size));
        }
        let mut works = true;
        for i in 0..SLOTS {
            works &= (gl.lock)(self.interop, 1, &self.objects[i]).as_bool();
            (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, self.framebuffers[i]);
            (gl.framebuffer_texture)(gl::DRAW_FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::TEXTURE_2D, self.names[i], 0);
            works &= (gl.check_framebuffer)(gl::DRAW_FRAMEBUFFER) == gl::FRAMEBUFFER_COMPLETE;
            self.draw(i);
            works &= (gl.unlock)(self.interop, 1, &self.objects[i]).as_bool();
        }
        before.restore(gl);
        match works && (gl.get_error)() == 0 && !fails!("copy") {
            true => Ok(()),
            false => Err(Reason::GlError),
        }
    }

    /// OpenGL counts rows from the bottom, everything else from the top, so the copy turns the picture.
    unsafe fn draw(&self, i: usize) {
        let (gl, (w, h)) = (&self.gl, (self.textures.size.0 as i32, self.textures.size.1 as i32));
        if let Some(s) = &self.smooth {
            (gl.bind_framebuffer)(gl::READ_FRAMEBUFFER, 0);
            (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, s.framebuffer);
            (gl.blit)(0, 0, w, h, 0, 0, w, h, gl::COLOR, gl::NEAREST);
            (gl.bind_framebuffer)(gl::READ_FRAMEBUFFER, s.framebuffer);
        }
        (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, self.framebuffers[i]);
        (gl.blit)(0, 0, w, h, 0, h, w, 0, gl::COLOR, gl::NEAREST);
    }

    /// One picture. If every texture is in use, this one is left out.
    pub unsafe fn take(&mut self, link: &Block) -> Result<(), Reason> {
        let Some(i) = link.claim(self.generation) else {
            link.missed.fetch_add(1, Relaxed);
            return Ok(());
        };
        let gl = &self.gl;
        let before = Before::save(gl);
        let mut works = (gl.lock)(self.interop, 1, &self.objects[i]).as_bool() && !fails!("lock");
        if works {
            self.draw(i);
            works = (gl.unlock)(self.interop, 1, &self.objects[i]).as_bool();
        }
        before.restore(gl);
        if !works {
            return Err(Reason::GlError);
        }
        // The chip carries this out after the copy, and the worker then hands the picture over.
        let d = &self.textures.device;
        let number = d.issued.fetch_add(1, Relaxed) + 1;
        link.sent(self.generation, i, number);
        d.context.Signal(&d.fence, number).map_err(|_| Reason::DeviceLost)?;
        d.context.Flush();
        Ok(())
    }

    /// Gives one texture back, and at the end the rest. Returns whether that was all. Needs the
    /// context this was made with to be current.
    pub unsafe fn free_one(&mut self) -> bool {
        let gl = &self.gl;
        if let Some(object) = self.objects.iter_mut().find(|o| !o.is_invalid()) {
            let _ = (gl.unregister)(self.interop, std::mem::take(object));
            return false;
        }
        if let Some(s) = self.smooth.take() {
            (gl.delete_framebuffers)(1, &s.framebuffer);
            (gl.delete_renderbuffers)(1, &s.renderbuffer);
        }
        (gl.delete_framebuffers)(SLOTS as i32, self.framebuffers.as_ptr());
        (gl.delete_textures)(SLOTS as i32, self.names.as_ptr());
        let _ = (gl.close_device)(self.interop);
        true
    }

    /// Everything at once.
    pub unsafe fn free(mut self) {
        while !self.free_one() {}
    }

    /// For when the context is gone. The driver may still know the textures, so they stay.
    pub fn abandon(self) {
        let _ = ManuallyDrop::new(self);
    }
}

impl Smooth {
    unsafe fn new(gl: &Gl, (w, h): (u32, u32)) -> Smooth {
        let bound = gl.integer(gl::RENDERBUFFER_BINDING);
        let (mut framebuffer, mut renderbuffer) = (0, 0);
        (gl.gen_framebuffers)(1, &mut framebuffer);
        (gl.gen_renderbuffers)(1, &mut renderbuffer);
        (gl.bind_renderbuffer)(gl::RENDERBUFFER, renderbuffer);
        (gl.renderbuffer_storage)(gl::RENDERBUFFER, gl::RGBA8, w as i32, h as i32);
        (gl.bind_framebuffer)(gl::DRAW_FRAMEBUFFER, framebuffer);
        (gl.framebuffer_renderbuffer)(gl::DRAW_FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::RENDERBUFFER, renderbuffer);
        (gl.bind_renderbuffer)(gl::RENDERBUFFER, bound as u32);
        Smooth { framebuffer, renderbuffer }
    }
}
