//! The recorder's view of the shared textures.

use crate::Picture;
use cliper_hook_link::{Block, SLOTS};
use std::sync::atomic::Ordering::*;
use windows::core::Interface;
use windows::Win32::Foundation::{HANDLE, S_OK};
use windows::Win32::Graphics::Direct3D11::*;

#[derive(Clone, Copy, PartialEq)]
pub struct Layout {
    generation: u32,
    pub adapter: u64,
    pub size: (u32, u32),
    textures: [u64; SLOTS],
}

/// What the game offers at the moment, or `None` while it replaces its textures.
pub fn layout(link: &Block, session: u32) -> Option<Layout> {
    let generation = link.generation.load(Acquire);
    if generation % 2 == 1 || link.ready.load(Relaxed) != session {
        return None;
    }
    let l = Layout {
        generation,
        adapter: link.adapter.load(Relaxed),
        size: (link.width.load(Relaxed), link.height.load(Relaxed)),
        textures: std::array::from_fn(|i| link.slots[i].texture.load(Relaxed)),
    };
    std::sync::atomic::fence(Acquire);
    (link.generation.load(Relaxed) == generation).then_some(l)
}

pub struct Reading {
    layout: Layout,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    textures: [ID3D11Texture2D; SLOTS],
    /// Tells when our graphics chip is done with a texture, so that the game may draw into it again.
    done: [ID3D11Query; SLOTS],
    current: Option<usize>,
    /// Given up by the caller, but perhaps still being read by the chip.
    leaving: Vec<usize>,
    last: u64,
}

impl Reading {
    pub fn fits(&self, layout: &Layout, device: &ID3D11Device) -> bool {
        self.layout == *layout && self.device == *device
    }

    /// `None` if the game replaced its textures again in the meantime.
    pub fn open(link: &Block, layout: Layout, device: &ID3D11Device) -> windows::core::Result<Option<Reading>> {
        let (mut textures, mut done) = (Vec::new(), Vec::new());
        for handle in layout.textures {
            let (mut t, mut q) = (None, None);
            unsafe {
                if let Err(e) = device.OpenSharedResource::<ID3D11Texture2D>(HANDLE(handle as _), &mut t) {
                    return if link.generation.load(Acquire) == layout.generation { Err(e) } else { Ok(None) };
                }
                device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut q))?;
            }
            textures.extend(t);
            done.extend(q);
        }
        let context = unsafe { device.GetImmediateContext()? };
        let (Ok(textures), Ok(done)) = (textures.try_into(), done.try_into()) else { return Ok(None) };
        Ok(Some(Reading { layout, device: device.clone(), context, textures, done, current: None, leaving: Vec::with_capacity(SLOTS), last: 0 }))
    }

    pub fn next(&mut self, link: &Block) -> Option<Picture<'_>> {
        let generation = self.layout.generation;
        if let Some(i) = self.current.take() {
            unsafe { self.context.End(&self.done[i]) };
            self.leaving.push(i);
        }
        let (context, done) = (&self.context, &self.done);
        self.leaving.retain(|&i| {
            let finished = unsafe { query(context, &done[i]) };
            if finished {
                link.give_back(generation, i);
            }
            !finished
        });
        let (i, number) = link.take(generation, self.last)?;
        self.current = Some(i);
        self.last = number;
        Some(Picture { texture: &self.textures[i], size: self.layout.size, number })
    }
}

/// Whether the chip has passed this point. Does not wait.
unsafe fn query(context: &ID3D11DeviceContext, q: &ID3D11Query) -> bool {
    // The safe wrapper cannot tell "not yet" from "yes", as both count as success.
    let hr = (Interface::vtable(context).GetData)(context.as_raw(), q.as_raw(), std::ptr::null_mut(), 0, 0);
    hr == S_OK
}
