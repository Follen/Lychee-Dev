//! D3D11 immediate-context renderer shared by headless and windowed hosts.
use crate::{scene::*, text::TextEngine};
use std::{collections::HashMap, path::Path};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_POINTER, HWND, RECT},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, Result, s},
};

mod text_runs;
const VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/quad.vs"));
const PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/quad.ps"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererAdapter {
    Hardware,
    Warp,
    Auto,
}

pub struct D3D11UiRenderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    raster: ID3D11RasterizerState,
    sampler: ID3D11SamplerState,
    blends: Vec<ID3D11BlendState>,
    constants: ID3D11Buffer,
    textures: HashMap<u32, ID3D11ShaderResourceView>,
    size: [u32; 2],
    text: Option<TextEngine>,
}

fn created<T>(f: impl FnOnce(*mut Option<T>) -> Result<()>) -> Result<T> {
    let mut result = None;
    f(&mut result)?;
    result.ok_or_else(|| E_POINTER.into())
}
fn invalid(s: &str) -> Error {
    Error::new(E_INVALIDARG, s)
}
fn texture_desc(size: [u32; 2], format: DXGI_FORMAT) -> Result<D3D11_TEXTURE2D_DESC> {
    if size.contains(&0) || size.iter().any(|&v| v > 16384) {
        return Err(invalid("texture dimensions outside D3D11 limits"));
    }
    Ok(D3D11_TEXTURE2D_DESC {
        Width: size[0],
        Height: size[1],
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    })
}
fn target(
    device: &ID3D11Device,
    size: [u32; 2],
) -> Result<(ID3D11Texture2D, ID3D11RenderTargetView)> {
    let mut desc = texture_desc(size, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?;
    desc.BindFlags = (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32;
    unsafe {
        let tex = created(|out| device.CreateTexture2D(&desc, None, Some(out)))?;
        let view = created(|out| device.CreateRenderTargetView(&tex, None, Some(out)))?;
        Ok((tex, view))
    }
}

fn blend_desc(mode: UiBlendMode) -> D3D11_BLEND_DESC {
    use UiBlendMode::*;
    let (src, dst) = match mode {
        Disable | AlphaKey => (D3D11_BLEND_ONE, D3D11_BLEND_ZERO),
        Blend => (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA),
        Add => (D3D11_BLEND_ONE, D3D11_BLEND_ONE),
        Mod => (D3D11_BLEND_DEST_COLOR, D3D11_BLEND_ZERO),
        Mod2x => (D3D11_BLEND_DEST_COLOR, D3D11_BLEND_SRC_COLOR),
    };
    let alpha = match mode {
        Mod | Mod2x | Add => (D3D11_BLEND_ZERO, D3D11_BLEND_ONE),
        _ => (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA),
    };
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: (!matches!(mode, Disable | AlphaKey)).into(),
        SrcBlend: src,
        DestBlend: dst,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: alpha.0,
        DestBlendAlpha: alpha.1,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    desc
}
impl D3D11UiRenderer {
    pub fn new_warp(size: [u32; 2]) -> Result<Self> {
        Self::new(size, RendererAdapter::Warp)
    }
    pub fn new(size: [u32; 2], adapter: RendererAdapter) -> Result<Self> {
        let create = |driver| unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                driver,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            Ok::<_, Error>((device.ok_or(E_POINTER)?, context.ok_or(E_POINTER)?))
        };
        let (device, context) = match adapter {
            RendererAdapter::Warp => create(D3D_DRIVER_TYPE_WARP),
            RendererAdapter::Hardware => create(D3D_DRIVER_TYPE_HARDWARE),
            RendererAdapter::Auto => {
                create(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create(D3D_DRIVER_TYPE_WARP))
            }
        }?;
        let (target, rtv) = target(&device, size)?;
        unsafe {
            let vs = created(|o| device.CreateVertexShader(VS, None, Some(o)))?;
            let ps = created(|o| device.CreatePixelShader(PS, None, Some(o)))?;
            let v2 = DXGI_FORMAT_R32G32_FLOAT;
            let v4 = DXGI_FORMAT_R32G32B32A32_FLOAT;
            let t = s!("TEXCOORD");
            let fields = [
                (s!("POSITION"), 0, v2, 0),
                (t, 0, v2, 8),
                (s!("COLOR"), 0, v4, 16),
                (t, 1, v2, 32),
                (t, 2, v2, 40),
                (t, 3, v2, 48),
                (t, 4, v4, 56),
                (s!("FLAGS"), 0, DXGI_FORMAT_R32_UINT, 72),
                (t, 5, DXGI_FORMAT_R32_FLOAT, 76),
                (t, 6, DXGI_FORMAT_R32_FLOAT, 80),
            ];
            let fields = fields.map(|(name, index, format, offset)| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: index,
                Format: format,
                AlignedByteOffset: offset,
                ..Default::default()
            });
            let layout = created(|o| device.CreateInputLayout(&fields, VS, Some(o)))?;
            let raster = created(|o| {
                device.CreateRasterizerState(
                    &D3D11_RASTERIZER_DESC {
                        FillMode: D3D11_FILL_SOLID,
                        CullMode: D3D11_CULL_NONE,
                        DepthClipEnable: true.into(),
                        ScissorEnable: true.into(),
                        ..Default::default()
                    },
                    Some(o),
                )
            })?;
            let addr = D3D11_TEXTURE_ADDRESS_CLAMP;
            let sampler = created(|o| {
                device.CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                        AddressU: addr,
                        AddressV: addr,
                        AddressW: addr,
                        ComparisonFunc: D3D11_COMPARISON_NEVER,
                        MaxAnisotropy: 1,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(o),
                )
            })?;
            use UiBlendMode::*;
            let blends = [Disable, Blend, AlphaKey, Add, Mod, Mod2x]
                .into_iter()
                .map(|m| created(|o| device.CreateBlendState(&blend_desc(m), Some(o))))
                .collect::<Result<_>>()?;
            let constants = created(|o| {
                device.CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: 32,
                        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(o),
                )
            })?;
            Ok(Self {
                device,
                context,
                target,
                rtv,
                vs,
                ps,
                layout,
                raster,
                sampler,
                blends,
                constants,
                textures: HashMap::new(),
                size,
                text: None,
            })
        }
    }

    pub fn resize(&mut self, size: [u32; 2]) -> Result<()> {
        if self.size != size {
            (self.target, self.rtv) = target(&self.device, size)?;
            self.size = size;
        }
        Ok(())
    }
    fn text_engine(&mut self) -> Result<&mut TextEngine> {
        if self.text.is_none() {
            self.text = Some(TextEngine::new()?);
        }
        self.text.as_mut().ok_or_else(|| E_POINTER.into())
    }
    pub fn set_fallback_font(&mut self, bytes: &[u8]) -> Result<()> {
        self.text_engine()?.set_fallback_font(bytes)
    }
    pub fn load_font(&mut self, key: &str, bytes: &[u8]) -> Result<()> {
        self.text_engine()?.load_font(key, bytes)
    }
    pub fn measure_text(&self, run: &TextDrawRun) -> Result<crate::text::TextMetrics> {
        self.text
            .as_ref()
            .ok_or_else(|| invalid("text measurement requires a loaded font"))?
            .measure_text(run)
    }
    pub fn upload(&mut self, id: u32, upload: &GpuTextureUpload) -> Result<()> {
        use GpuTextureUpload::*;
        let (mips, format, block, bytes) = match upload {
            Rgba8(m) => (m, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1, 4),
            Bc1Srgb(m) => (m, DXGI_FORMAT_BC1_UNORM_SRGB, 4, 8),
            Bc2Srgb(m) => (m, DXGI_FORMAT_BC2_UNORM_SRGB, 4, 16),
            Bc3Srgb(m) => (m, DXGI_FORMAT_BC3_UNORM_SRGB, 4, 16),
        };
        let view = self.upload_mips(mips, format, block, bytes)?;
        self.textures.insert(id, view);
        Ok(())
    }
    fn upload_mips(
        &self,
        mips: &TextureMips,
        format: DXGI_FORMAT,
        block: u32,
        bytes: u32,
    ) -> Result<ID3D11ShaderResourceView> {
        let mut desc = texture_desc(mips.size, format)?;
        if mips.levels.is_empty()
            || mips.levels.len() > mips.size[0].max(mips.size[1]).ilog2() as usize + 1
        {
            return Err(invalid("invalid mip count"));
        }
        desc.MipLevels = mips.levels.len() as u32;
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let mut data = Vec::new();
        for (level, buf) in mips.levels.iter().enumerate() {
            let [w, h] = mips.size.map(|n| (n >> level).max(1));
            let pitch = w.div_ceil(block) * bytes;
            if buf.len() != pitch as usize * h.div_ceil(block) as usize {
                return Err(invalid("texture mip byte length mismatch"));
            }
            data.push(D3D11_SUBRESOURCE_DATA {
                pSysMem: buf.as_ptr().cast(),
                SysMemPitch: pitch,
                SysMemSlicePitch: 0,
            });
        }
        unsafe {
            let tex = created(|o| {
                self.device
                    .CreateTexture2D(&desc, Some(data.as_ptr()), Some(o))
            })?;
            created(|o| self.device.CreateShaderResourceView(&tex, None, Some(o)))
        }
    }

    pub fn render(&mut self, scene: &FrameScene) -> Result<()> {
        for run in scene.runs.iter().filter(|r| r.index_count != 0) {
            let end = run
                .index_start
                .checked_add(run.index_count)
                .ok_or_else(|| invalid("index overflow"))?;
            if scene
                .indices
                .get(run.index_start as usize..end as usize)
                .is_none_or(|s| s.iter().any(|&i| i as usize >= scene.vertices.len()))
            {
                return Err(invalid("invalid draw indices"));
            }
            for id in [run.texture_srv_id, run.mask0_srv_id, run.mask1_srv_id]
                .into_iter()
                .flatten()
            {
                if !self.textures.contains_key(&id) {
                    return Err(invalid("draw references unknown texture"));
                }
            }
        }
        let expanded = self.prepare_text(scene)?;
        let scene = expanded.as_ref().map_or(scene, |e| &e.scene);
        let ctx = &self.context;
        unsafe {
            if scene.runs.iter().all(|r| r.index_count == 0) {
                ctx.ClearRenderTargetView(&self.rtv, &scene.clear);
                return Ok(());
            }
            let vb = self.buffer(&scene.vertices, D3D11_BIND_VERTEX_BUFFER)?;
            let ib = self.buffer(&scene.indices, D3D11_BIND_INDEX_BUFFER)?;
            ctx.ClearRenderTargetView(&self.rtv, &scene.clear);
            ctx.IASetVertexBuffers(
                0,
                1,
                Some(&Some(vb)),
                Some(&(size_of::<UiVertex>() as u32)),
                Some(&0),
            );
            ctx.IASetIndexBuffer(&ib, DXGI_FORMAT_R32_UINT, 0);
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size[0] as f32,
                Height: self.size[1] as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            ctx.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            for run in scene.runs.iter().filter(|r| r.index_count != 0) {
                let [left, top, right, bottom] = intersect_clip(
                    run.scissor_rect,
                    [0, 0, self.size[0] as i32, self.size[1] as i32],
                );
                if right <= left || bottom <= top {
                    continue;
                }
                ctx.RSSetScissorRects(Some(&[RECT {
                    left,
                    top,
                    right,
                    bottom,
                }]));
                let mut views = [None, None, None];
                let mut bits = 0;
                for (n, id) in [run.texture_srv_id, run.mask0_srv_id, run.mask1_srv_id]
                    .into_iter()
                    .enumerate()
                {
                    if let Some(id) = id {
                        let atlas = expanded.as_ref().and_then(|e| e.atlases.get(&id));
                        if atlas.is_some() && n == 0 {
                            bits |= 8;
                        }
                        views[n] = Some(
                            atlas
                                .or_else(|| expanded.as_ref().and_then(|e| e.colored.get(&id)))
                                .or_else(|| self.textures.get(&id))
                                .ok_or_else(|| invalid("draw references unknown texture"))?
                                .clone(),
                        );
                        bits |= 1 << n;
                    }
                }
                let data = [
                    (self.size[0] as f32).to_bits(),
                    (self.size[1] as f32).to_bits(),
                    run.blend_mode as u32,
                    run.address_mode as u32,
                    bits,
                    0,
                    0,
                    0,
                ];
                ctx.UpdateSubresource(&self.constants, 0, None, data.as_ptr().cast(), 0, 0);
                ctx.PSSetShaderResources(0, Some(&views));
                ctx.OMSetBlendState(&self.blends[run.blend_mode as usize], None, u32::MAX);
                ctx.DrawIndexed(run.index_count, run.index_start, 0);
            }
            Ok(())
        }
    }
    fn buffer<T>(&self, items: &[T], bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
        let len = u32::try_from(std::mem::size_of_val(items))
            .map_err(|_| invalid("geometry buffer too large"))?;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: len,
            BindFlags: bind.0 as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: items.as_ptr().cast(),
            ..Default::default()
        };
        unsafe { created(|o| self.device.CreateBuffer(&desc, Some(&data), Some(o))) }
    }
    pub fn readback_rgba8(&self) -> Result<Vec<u8>> {
        let mut desc = texture_desc(self.size, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)?;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let pitch = self.size[0] as usize * 4;
        let mut bytes = vec![0; pitch * self.size[1] as usize];
        unsafe {
            let staging = created(|o| self.device.CreateTexture2D(&desc, None, Some(o)))?;
            self.context.CopyResource(&staging, &self.target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (row, out) in bytes.chunks_exact_mut(pitch).enumerate() {
                let addr = mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize);
                out.copy_from_slice(std::slice::from_raw_parts(addr, pitch));
            }
            self.context.Unmap(&staging, 0);
        }
        Ok(bytes)
    }
    pub fn save_png(&self, path: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
        image::save_buffer_with_format(
            path,
            &self.readback_rgba8()?,
            self.size[0],
            self.size[1],
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        Ok(())
    }
    /// # Safety
    /// The caller owns the live window on the creating thread.
    pub unsafe fn swapchain(&self, hwnd: HWND) -> Result<IDXGISwapChain1> {
        let device: IDXGIDevice = self.device.cast()?;
        unsafe {
            let factory: IDXGIFactory2 = device.GetAdapter()?.GetParent()?;
            factory.CreateSwapChainForHwnd(
                &self.device,
                hwnd,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: self.size[0],
                    Height: self.size[1],
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    ..Default::default()
                },
                None,
                None,
            )
        }
    }
    pub fn present_to_swapchain(&self, chain: &IDXGISwapChain1) -> Result<()> {
        unsafe {
            let tex: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            let owner = tex.GetDevice()?;
            if owner != self.device
                || [desc.Width, desc.Height] != self.size
                || desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM
            {
                return Err(invalid("incompatible swap chain"));
            }
            self.context.CopyResource(&tex, &self.target);
            chain.Present(1, DXGI_PRESENT(0)).ok()
        }
    }
}
