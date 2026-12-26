//! Scales a captured image, draws the mouse pointer and converts the result to the encoder's
//! colour format, all on the GPU.
//!
//! Scaling uses our own shader. Graphics drivers can scale too, but their quality varies: on some
//! chips the result is visibly soft, and no bitrate brings the lost detail back.

use crate::capture::Image;
use crate::gpu::Gpu;
use crate::pointer::Pointer;
use crate::{Context, Result};
use windows::core::{Interface, BOOL};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub struct Converter {
    painter: Painter,
    device: ID3D11VideoDevice,
    ctx: ID3D11VideoContext1,
    out: (u32, u32),
    fps: u32,
    /// One for captured pictures and one for the canvas, if their sizes differ.
    processors: Vec<Processor>,
}

/// The part of the graphics chip that turns RGB into the encoder's colours, set up for one size.
struct Processor {
    input: (u32, u32),
    list: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
    /// Views are cached, because both sides reuse a handful of textures.
    inputs: Vec<(usize, ID3D11VideoProcessorInputView)>,
    outputs: Vec<(usize, u32, ID3D11VideoProcessorOutputView)>,
    placed: Option<(RECT, RECT)>,
}

impl Converter {
    pub fn new(gpu: &Gpu, out: (u32, u32), fps: u32) -> Result<Converter> {
        let device: ID3D11VideoDevice = gpu.device.cast().ctx("this graphics driver cannot process video")?;
        Ok(Converter { painter: Painter::new(gpu, out)?, device, ctx: gpu.ctx.cast()?, out, fps, processors: Vec::new() })
    }

    /// Lets go of the pictures of a source that is gone.
    pub fn forget(&mut self) {
        self.processors.clear();
        self.painter.views.clear();
    }

    fn processor(&self, input: (u32, u32)) -> Result<Processor> {
        let rate = DXGI_RATIONAL { Numerator: self.fps, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: self.out.0,
            OutputHeight: self.out.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let ctx = &self.ctx;
        unsafe {
            let list = self.device.CreateVideoProcessorEnumerator(&desc).ctx("setting up video conversion")?;
            let vp = self.device.CreateVideoProcessor(&list, 0).ctx("setting up video conversion")?;
            // Drivers like to "improve" video with noise filters. Games should look like the game.
            ctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            ctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            ctx.VideoProcessorSetStreamColorSpace1(&vp, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            ctx.VideoProcessorSetOutputColorSpace1(&vp, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            Ok(Processor { input, list, vp, inputs: Vec::new(), outputs: Vec::new(), placed: None })
        }
    }

    /// Draws a captured picture into the encoder's frame.
    pub fn run(&mut self, image: &Image, dst: &ID3D11Texture2D, slice: u32) -> Result<()> {
        let (area, dest) = arrange(image.area, self.out);
        let same_size = area.right - area.left == dest.right && area.bottom - area.top == dest.bottom;
        if same_size && image.pointer.is_none() {
            return self.convert(image.texture, area, dest, dst, slice);
        }
        let canvas = self.painter.paint(image.texture, area, dest, image.pointer.as_ref())?;
        let full = RECT { left: 0, top: 0, right: self.out.0 as i32, bottom: self.out.1 as i32 };
        self.convert(&canvas, full, full, dst, slice)
    }

    fn convert(&mut self, src: &ID3D11Texture2D, area: RECT, dest: RECT, dst: &ID3D11Texture2D, slice: u32) -> Result<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut desc) };
        let size = (desc.Width, desc.Height);
        let i = match self.processors.iter().position(|p| p.input == size) {
            Some(i) => i,
            None => {
                let new = self.processor(size)?;
                remember(&mut self.processors, 2, new);
                self.processors.len() - 1
            }
        };
        let p = &mut self.processors[i];
        let input = p.input(&self.device, src)?;
        let output = p.output(&self.device, dst, slice)?;
        unsafe {
            if p.placed != Some((area, dest)) {
                self.ctx.VideoProcessorSetStreamSourceRect(&p.vp, 0, true, Some(&area));
                self.ctx.VideoProcessorSetStreamDestRect(&p.vp, 0, true, Some(&dest));
                p.placed = Some((area, dest));
            }
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(input)),
                ..Default::default()
            };
            let r = self.ctx.VideoProcessorBlt(&p.vp, &output, 0, std::slice::from_ref(&stream));
            drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
            r.ctx("converting a frame")
        }
    }
}

impl Processor {
    fn input(&mut self, device: &ID3D11VideoDevice, t: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        let id = t.as_raw() as usize;
        if let Some((_, v)) = self.inputs.iter().find(|(k, _)| *k == id) {
            return Ok(v.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut v = None;
        unsafe { device.CreateVideoProcessorInputView(t, &self.list, &desc, Some(&mut v)).ctx("reading a captured frame")? };
        Ok(remember(&mut self.inputs, 8, (id, v.unwrap())).1.clone())
    }

    fn output(&mut self, device: &ID3D11VideoDevice, t: &ID3D11Texture2D, slice: u32) -> Result<ID3D11VideoProcessorOutputView> {
        let id = t.as_raw() as usize;
        if let Some((.., v)) = self.outputs.iter().find(|(k, s, _)| *k == id && *s == slice) {
            return Ok(v.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
            },
        };
        let mut v = None;
        unsafe { device.CreateVideoProcessorOutputView(t, &self.list, &desc, Some(&mut v)).ctx("writing a converted frame")? };
        Ok(remember(&mut self.outputs, 32, (id, slice, v.unwrap())).2.clone())
    }
}

/// Adds to a small cache and forgets the oldest entry once it is full.
fn remember<T>(list: &mut Vec<T>, max: usize, item: T) -> &T {
    if list.len() >= max {
        list.remove(0);
    }
    list.push(item);
    list.last().unwrap()
}

/// Draws the scaled image and the mouse pointer onto a canvas of the output size.
struct Painter {
    gpu: Gpu,
    out: (u32, u32),
    canvas: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    copy: ID3D11PixelShader,
    scale: ID3D11PixelShader,
    params: ID3D11Buffer,
    blend: ID3D11BlendState,
    samplers: [Option<ID3D11SamplerState>; 2],
    views: Vec<(usize, ID3D11ShaderResourceView)>,
    border: Option<RECT>,
}

impl Painter {
    fn new(gpu: &Gpu, out: (u32, u32)) -> Result<Painter> {
        unsafe {
            let d = &gpu.device;
            let canvas = gpu.texture(out.0, out.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 as u32)?;
            let (mut target, mut vs, mut copy, mut scale, mut params, mut blend) = (None, None, None, None, None, None);
            d.CreateRenderTargetView(&canvas, None, Some(&mut target))?;
            d.CreateVertexShader(include_bytes!("shaders/vs.cso"), None, Some(&mut vs))?;
            d.CreatePixelShader(include_bytes!("shaders/copy.cso"), None, Some(&mut copy))?;
            d.CreatePixelShader(include_bytes!("shaders/scale.cso"), None, Some(&mut scale))?;
            let desc = D3D11_BUFFER_DESC { ByteWidth: 48, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            d.CreateBuffer(&desc, None, Some(&mut params))?;
            let mut b = D3D11_BLEND_DESC::default();
            b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: BOOL(1),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            d.CreateBlendState(&b, Some(&mut blend))?;
            let sampler = |filter| -> Result<Option<ID3D11SamplerState>> {
                let desc = D3D11_SAMPLER_DESC {
                    Filter: filter,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    ..Default::default()
                };
                let mut s = None;
                d.CreateSamplerState(&desc, Some(&mut s))?;
                Ok(s)
            };
            Ok(Painter {
                gpu: gpu.clone(),
                out,
                canvas,
                target: target.unwrap(),
                vs: vs.unwrap(),
                copy: copy.unwrap(),
                scale: scale.unwrap(),
                params: params.unwrap(),
                blend: blend.unwrap(),
                samplers: [sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?, sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?],
                views: Vec::new(),
                border: None,
            })
        }
    }

    fn paint(&mut self, src: &ID3D11Texture2D, area: RECT, dest: RECT, pointer: Option<&Pointer>) -> Result<ID3D11Texture2D> {
        let view = self.view(src)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut desc) };
        let size = (desc.Width as f32, desc.Height as f32);
        let ctx = &self.gpu.ctx;
        let ratio = ((area.right - area.left) as f32 / (dest.right - dest.left) as f32, (area.bottom - area.top) as f32 / (dest.bottom - dest.top) as f32);
        unsafe {
            if self.border != Some(dest) {
                ctx.ClearRenderTargetView(&self.target, &[0.0, 0.0, 0.0, 1.0]);
                self.border = Some(dest);
            }
            ctx.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: self.out.0 as f32, Height: self.out.1 as f32, MaxDepth: 1.0, ..Default::default() }]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            ctx.PSSetSamplers(0, Some(&self.samplers));

            let part = [area.left as f32 / size.0, area.top as f32 / size.1, (area.right - area.left) as f32 / size.0, (area.bottom - area.top) as f32 / size.1];
            let shader = if ratio == (1.0, 1.0) { &self.copy } else { &self.scale };
            let place = [dest.left as f32, dest.top as f32, dest.right as f32, dest.bottom as f32];
            self.quad(&view, shader, None, place, part, [size.0, size.1, ratio.0, ratio.1]);
            if let Some(p) = pointer {
                let x = |v: i32| dest.left as f32 + (v - area.left) as f32 / ratio.0;
                let y = |v: i32| dest.top as f32 + (v - area.top) as f32 / ratio.1;
                let (w, h) = ((p.at.right - p.at.left) as f32, (p.at.bottom - p.at.top) as f32);
                let shader = if ratio == (1.0, 1.0) { &self.copy } else { &self.scale };
                let place = [x(p.at.left), y(p.at.top), x(p.at.right), y(p.at.bottom)];
                self.quad(&p.image, shader, Some(&self.blend), place, [0.0, 0.0, 1.0, 1.0], [w, h, ratio.0, ratio.1]);
            }
            // Unbind, so Windows may take the captured frame back and the canvas can be read.
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }
        Ok(self.canvas.clone())
    }

    /// Draws part of an image at `place`, given in output pixels.
    unsafe fn quad(&self, image: &ID3D11ShaderResourceView, shader: &ID3D11PixelShader, blend: Option<&ID3D11BlendState>, place: [f32; 4], part: [f32; 4], info: [f32; 4]) {
        let (w, h) = (self.out.0 as f32, self.out.1 as f32);
        let clip = [place[0] / w * 2.0 - 1.0, 1.0 - place[1] / h * 2.0, place[2] / w * 2.0 - 1.0, 1.0 - place[3] / h * 2.0];
        let data = [clip, part, info];
        let ctx = &self.gpu.ctx;
        ctx.UpdateSubresource(&self.params, 0, None, data.as_ptr().cast(), 0, 0);
        ctx.OMSetBlendState(blend, None, u32::MAX);
        ctx.PSSetShader(shader, None);
        ctx.PSSetShaderResources(0, Some(&[Some(image.clone())]));
        ctx.Draw(4, 0);
    }

    fn view(&mut self, t: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
        let id = t.as_raw() as usize;
        if let Some((_, v)) = self.views.iter().find(|(k, _)| *k == id) {
            return Ok(v.clone());
        }
        let mut v = None;
        unsafe { self.gpu.device.CreateShaderResourceView(t, None, Some(&mut v)).ctx("reading a captured frame")? };
        Ok(remember(&mut self.views, 8, (id, v.unwrap())).1.clone())
    }
}

/// Decides which part of the source is used and where it lands. If the sizes nearly match, the
/// edge is trimmed by a few pixels so every pixel can be copied exactly instead of being blurred.
fn arrange(area: RECT, out: (u32, u32)) -> (RECT, RECT) {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    let (ow, oh) = (out.0 as i32, out.1 as i32);
    let full = RECT { left: 0, top: 0, right: ow, bottom: oh };
    if (0..=16).contains(&(w - ow)) && (0..=16).contains(&(h - oh)) {
        let (x, y) = (area.left + (w - ow) / 2, area.top + (h - oh) / 2);
        return (RECT { left: x, top: y, right: x + ow, bottom: y + oh }, full);
    }
    (area, fit((w, h), out))
}

/// Where a whole picture has to be drawn on an output so that it ends up as `arrange` says. If the
/// sizes nearly match, its edges lie a few pixels outside.
pub fn place(size: (u32, u32), out: (u32, u32)) -> RECT {
    let whole = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
    let (area, dest) = arrange(whole, out);
    if area == whole {
        return dest;
    }
    RECT { left: -area.left, top: -area.top, right: whole.right - area.left, bottom: whole.bottom - area.top }
}

/// Centres `src` in `out` without distorting it. Differences of a few pixels are filled instead.
fn fit(src: (i32, i32), out: (u32, u32)) -> RECT {
    let (ow, oh) = (out.0 as i64, out.1 as i64);
    let (sw, sh) = (src.0.max(1) as i64, src.1.max(1) as i64);
    let (mut w, mut h) = (ow, oh);
    if sw * oh > sh * ow {
        h = (ow * sh / sw) & !1;
    } else {
        w = (oh * sw / sh) & !1;
    }
    if ow - w <= 8 && oh - h <= 8 {
        (w, h) = (ow, oh);
    }
    let (x, y) = (((ow - w) / 2) & !1, ((oh - h) / 2) & !1);
    RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

/// The recorded size for a screen: the chosen height, but never larger than the screen. A screen
/// that is only slightly larger, like 1366x768 for 720p, is recorded as it is.
pub fn output_size(src: (u32, u32), height: u32) -> (u32, u32) {
    let (w, h) = src;
    if h <= height + height / 9 {
        // Widths in steps of 16 suit every encoder; the difference is trimmed at the edges.
        return (w & !15, h & !1);
    }
    let out = (w as u64 * height as u64 + h as u64 / 2) / h as u64;
    (out as u32 & !1, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_sensible_output_sizes() {
        assert_eq!(output_size((1920, 1080), 720), (1280, 720));
        assert_eq!(output_size((1366, 768), 720), (1360, 768), "nearly the same size is not scaled");
        assert_eq!(output_size((1366, 768), 1080), (1360, 768), "never upscales");
        assert_eq!(output_size((1600, 900), 720), (1280, 720));
        assert_eq!(output_size((1920, 1200), 720), (1152, 720), "keeps 16:10");
        assert_eq!(output_size((3440, 1440), 1080), (2580, 1080), "keeps ultrawide");
        assert_eq!(output_size((3840, 2160), 1080), (1920, 1080));
    }

    #[test]
    fn trims_instead_of_scaling_when_sizes_nearly_match() {
        let (area, dest) = arrange(RECT { left: 0, top: 0, right: 1366, bottom: 768 }, (1360, 768));
        assert_eq!((area.left, area.right, dest.right), (3, 1363, 1360));
        let whole = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert_eq!(arrange(whole, (1280, 720)).0, whole);
    }

    #[test]
    fn places_a_whole_picture_like_a_trimmed_one() {
        let r = |l, t, r, b| RECT { left: l, top: t, right: r, bottom: b };
        assert_eq!(place((1920, 1080), (1920, 1080)), r(0, 0, 1920, 1080));
        assert_eq!(place((1366, 768), (1360, 768)), r(-3, 0, 1363, 768), "pixel for pixel, with the edges outside");
        assert_eq!(place((1920, 1080), (1280, 720)), r(0, 0, 1280, 720));
        assert_eq!(place((1024, 768), (1280, 720)), r(160, 0, 1120, 720), "a changed shape gets black bars");
    }

    #[test]
    fn letterboxes_only_when_the_shape_really_differs() {
        let r = fit((1366, 768), (1280, 720));
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1280, 720));
        let r = fit((1024, 768), (1280, 720));
        assert_eq!((r.left, r.right), (160, 1120));
        let r = fit((2560, 1080), (1280, 720));
        assert_eq!((r.top, r.bottom), (90, 630));
    }
}
