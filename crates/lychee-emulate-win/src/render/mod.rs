//! D3D11 immediate-context renderer shared by headless and windowed hosts.
use crate::{scene::*, text::TextEngine};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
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
const POST_VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/post.vs"));
const POST_PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/post.ps"));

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
    post_target: Option<(
        ID3D11Texture2D,
        ID3D11RenderTargetView,
        ID3D11ShaderResourceView,
    )>,
    staging: Option<(ID3D11Texture2D, [u32; 2])>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    post_vs: ID3D11VertexShader,
    post_ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    raster: ID3D11RasterizerState,
    samplers: [ID3D11SamplerState; 3],
    blends: Vec<ID3D11BlendState>,
    constants: ID3D11Buffer,
    post_constants: ID3D11Buffer,
    vb: Option<(ID3D11Buffer, usize)>,
    ib: Option<(ID3D11Buffer, usize)>,
    textures: HashMap<u32, ID3D11ShaderResourceView>,
    opaque_textures: HashSet<u32>,
    text_atlases: text_runs::TextAtlasCache,
    text_geometry: FrameScene,
    text_order: Vec<usize>,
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
    // Verified from Wow.exe SwapChain creation (0x3a4f5cb): 0x1c = DXGI_FORMAT_R8G8B8A8_UNORM.
    let mut desc = texture_desc(size, DXGI_FORMAT_R8G8B8A8_UNORM)?;
    desc.BindFlags = (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32;
    unsafe {
        let tex = created(|out| device.CreateTexture2D(&desc, None, Some(out)))?;
        let view = created(|out| device.CreateRenderTargetView(&tex, None, Some(out)))?;
        Ok((tex, view))
    }
}

fn blend_desc(mode: UiBlendMode) -> D3D11_BLEND_DESC {
    // Verified from Wow.exe CGxDeviceD3D11 blend tables (0x3a4a8d0 / 0x5283e10..0x5283e58).
    use UiBlendMode::*;
    let (src, dst) = match mode {
        Disable | AlphaKey => (D3D11_BLEND_ONE, D3D11_BLEND_ZERO),
        Blend => (D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA),
        Add => (D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ONE),
        Mod => (D3D11_BLEND_DEST_COLOR, D3D11_BLEND_ZERO),
        Mod2x => (D3D11_BLEND_DEST_COLOR, D3D11_BLEND_SRC_COLOR),
    };
    let alpha = match mode {
        Disable | AlphaKey => (D3D11_BLEND_ONE, D3D11_BLEND_ZERO),
        Blend => (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA),
        Add => (D3D11_BLEND_ZERO, D3D11_BLEND_ONE),
        Mod => (D3D11_BLEND_DEST_ALPHA, D3D11_BLEND_ZERO),
        Mod2x => (D3D11_BLEND_DEST_ALPHA, D3D11_BLEND_SRC_ALPHA),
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
            let post_vs = created(|o| device.CreateVertexShader(POST_VS, None, Some(o)))?;
            let post_ps = created(|o| device.CreatePixelShader(POST_PS, None, Some(o)))?;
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
                (t, 4, v2, 56),
                (t, 5, v4, 64),
                (s!("FLAGS"), 0, DXGI_FORMAT_R32_UINT, 80),
                (t, 6, DXGI_FORMAT_R32_FLOAT, 84),
                (t, 7, DXGI_FORMAT_R32_FLOAT, 88),
                (t, 8, DXGI_FORMAT_R32_FLOAT, 92),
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
            let make_sampler = |filter| {
                created(|o| {
                    device.CreateSamplerState(
                        &D3D11_SAMPLER_DESC {
                            Filter: filter,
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
                })
            };
            let samplers = [
                make_sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?,
                make_sampler(D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT)?,
                make_sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?,
            ];
            use UiBlendMode::*;
            let blends = [Disable, Blend, AlphaKey, Add, Mod, Mod2x]
                .into_iter()
                .map(|m| created(|o| device.CreateBlendState(&blend_desc(m), Some(o))))
                .collect::<Result<_>>()?;
            let make_cb = || {
                created(|o| {
                    device.CreateBuffer(
                        &D3D11_BUFFER_DESC {
                            ByteWidth: 32,
                            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(o),
                    )
                })
            };
            let constants = make_cb()?;
            let post_constants = make_cb()?;
            Ok(Self {
                device,
                context,
                target,
                rtv,
                post_target: None,
                staging: None,
                vs,
                ps,
                post_vs,
                post_ps,
                layout,
                raster,
                samplers,
                blends,
                constants,
                post_constants,
                vb: None,
                ib: None,
                textures: HashMap::new(),
                opaque_textures: HashSet::new(),
                text_atlases: text_runs::TextAtlasCache::default(),
                text_geometry: FrameScene::default(),
                text_order: Vec::new(),
                size,
                text: None,
            })
        }
    }

    pub fn resize(&mut self, size: [u32; 2]) -> Result<()> {
        if self.size != size {
            (self.target, self.rtv) = target(&self.device, size)?;
            self.post_target = None;
            self.staging = None;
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
        self.text_atlases.clear();
        self.text_engine()?.set_fallback_font(bytes)
    }
    pub fn load_font(&mut self, key: &str, bytes: &[u8]) -> Result<()> {
        self.text_atlases.clear();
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
        if self.text_atlases.contains_id(id) {
            self.text_atlases.clear();
        }
        let is_opaque = match upload {
            Rgba8(m) => m
                .levels
                .first()
                .is_some_and(|lvl| lvl.as_chunks::<4>().0.iter().all(|px| px[3] == 255)),
            Bc1Srgb(_) => false,
            Bc2Srgb(_) | Bc3Srgb(_) => false,
        };
        let (mips, format, block, bytes) = match upload {
            Rgba8(m) => (m, DXGI_FORMAT_R8G8B8A8_UNORM, 1, 4),
            Bc1Srgb(m) => (m, DXGI_FORMAT_BC1_UNORM, 4, 8),
            Bc2Srgb(m) => (m, DXGI_FORMAT_BC2_UNORM, 4, 16),
            Bc3Srgb(m) => (m, DXGI_FORMAT_BC3_UNORM, 4, 16),
        };
        let view = self.upload_mips(mips, format, block, bytes)?;
        self.textures.insert(id, view);
        if is_opaque {
            self.opaque_textures.insert(id);
        } else {
            self.opaque_textures.remove(&id);
        }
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
            for id in [
                run.texture_srv_id,
                run.mask0_srv_id,
                run.mask1_srv_id,
                run.mask2_srv_id,
            ]
            .into_iter()
            .flatten()
            {
                if !self.textures.contains_key(&id) {
                    return Err(invalid("draw references unknown texture"));
                }
            }
        }
        if scene.text.is_empty() {
            return self.draw_geometry(scene);
        }
        let mut expanded = std::mem::take(&mut self.text_geometry);
        let result = self
            .prepare_text(scene, &mut expanded)
            .and_then(|()| self.draw_geometry(&expanded));
        self.text_geometry = expanded;
        result
    }

    fn draw_geometry(&mut self, scene: &FrameScene) -> Result<()> {
        let needs_post = !scene.post_process.is_identity();
        let draw_rtv = if needs_post {
            if self.post_target.is_none() {
                let (tex, rtv) = target(&self.device, self.size)?;
                let srv = unsafe {
                    created(|o| self.device.CreateShaderResourceView(&tex, None, Some(o)))
                }?;
                self.post_target = Some((tex, rtv, srv));
            }
            self.post_target.as_ref().expect("post target").1.clone()
        } else {
            self.rtv.clone()
        };
        if scene.runs.iter().all(|r| r.index_count == 0) {
            unsafe {
                self.context.ClearRenderTargetView(&draw_rtv, &scene.clear);
            }
            if needs_post {
                self.run_post_process(scene.post_process);
            }
            return Ok(());
        }
        let vb = Self::update_dynamic_buffer(
            &self.device,
            &self.context,
            &mut self.vb,
            &scene.vertices,
            D3D11_BIND_VERTEX_BUFFER,
        )?;
        let ib = Self::update_dynamic_buffer(
            &self.device,
            &self.context,
            &mut self.ib,
            &scene.indices,
            D3D11_BIND_INDEX_BUFFER,
        )?;
        let ctx = &self.context;
        let samplers = [
            Some(self.samplers[0].clone()),
            Some(self.samplers[1].clone()),
            Some(self.samplers[2].clone()),
        ];
        unsafe {
            ctx.ClearRenderTargetView(&draw_rtv, &scene.clear);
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
            ctx.PSSetSamplers(0, Some(&samplers));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size[0] as f32,
                Height: self.size[1] as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            ctx.OMSetRenderTargets(Some(&[Some(draw_rtv)]), None);
            let mut previous_constants = None;
            let mut previous_textures = None;
            let mut bits = 0;
            let mut previous_clip = None;
            let mut previous_blend = None;
            for run in scene.runs.iter().filter(|r| r.index_count != 0) {
                let [left, top, right, bottom] = intersect_clip(
                    run.scissor_rect,
                    [0, 0, self.size[0] as i32, self.size[1] as i32],
                );
                if right <= left || bottom <= top {
                    continue;
                }
                let clip = [left, top, right, bottom];
                if previous_clip != Some(clip) {
                    ctx.RSSetScissorRects(Some(&[RECT {
                        left,
                        top,
                        right,
                        bottom,
                    }]));
                    previous_clip = Some(clip);
                }
                let textures = [
                    run.texture_srv_id,
                    run.mask0_srv_id,
                    run.mask1_srv_id,
                    run.mask2_srv_id,
                ];
                if previous_textures != Some(textures) {
                    bits = self.bind_textures(textures)?;
                    previous_textures = Some(textures);
                }
                let wu = if run.wrap_u == TexWrapMode::Clamp
                    && matches!(
                        run.address_mode,
                        TexAddressMode::TileU | TexAddressMode::TileUV
                    ) {
                    TexWrapMode::Repeat
                } else {
                    run.wrap_u
                };
                let wv = if run.wrap_v == TexWrapMode::Clamp
                    && matches!(
                        run.address_mode,
                        TexAddressMode::TileV | TexAddressMode::TileUV
                    ) {
                    TexWrapMode::Repeat
                } else {
                    run.wrap_v
                };
                let base_wrap = (wu as u32) | ((wv as u32) << 4);
                let mask_wrap = (run.mask_wrap[0][0] as u32)
                    | ((run.mask_wrap[0][1] as u32) << 4)
                    | ((run.mask_wrap[1][0] as u32) << 8)
                    | ((run.mask_wrap[1][1] as u32) << 12)
                    | ((run.mask_wrap[2][0] as u32) << 16)
                    | ((run.mask_wrap[2][1] as u32) << 20);
                let data = [
                    (self.size[0] as f32).to_bits(),
                    (self.size[1] as f32).to_bits(),
                    run.blend_mode as u32,
                    run.address_mode as u32,
                    bits,
                    run.filter_mode as u32,
                    base_wrap,
                    mask_wrap,
                ];
                if previous_constants != Some(data) {
                    ctx.UpdateSubresource(&self.constants, 0, None, data.as_ptr().cast(), 0, 0);
                    previous_constants = Some(data);
                }
                if previous_blend != Some(run.blend_mode) {
                    ctx.OMSetBlendState(&self.blends[run.blend_mode as usize], None, u32::MAX);
                    previous_blend = Some(run.blend_mode);
                }
                ctx.DrawIndexed(run.index_count, run.index_start, 0);
            }
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None]));
        }
        if needs_post {
            self.run_post_process(scene.post_process);
        }
        Ok(())
    }

    fn bind_textures(&self, ids: [Option<u32>; 4]) -> Result<u32> {
        let mut views = [None, None, None, None];
        let mut bits = 0;
        for (n, id) in ids.into_iter().enumerate() {
            let Some(id) = id else { continue };
            let glyph = self.text_atlases.glyph_srv(id);
            if n == 0 && glyph.is_some() {
                bits |= 16;
            } else if n > 0 && self.opaque_textures.contains(&id) {
                bits |= 1 << (4 + n);
            }
            views[n] = Some(
                glyph
                    .or_else(|| self.text_atlases.color_srv(id))
                    .or_else(|| self.textures.get(&id))
                    .ok_or_else(|| invalid("draw references unknown texture"))?
                    .clone(),
            );
            bits |= 1 << n;
        }
        unsafe {
            self.context.PSSetShaderResources(0, Some(&views));
        }
        Ok(bits)
    }

    fn run_post_process(&self, post: PostProcessConfig) {
        let Some((_, _, src_srv)) = &self.post_target else {
            return;
        };
        let ctx = &self.context;
        let data = [
            post.contrast.to_bits(),
            post.brightness.to_bits(),
            post.gamma.to_bits(),
            u32::from(post.colorblind_mode),
            post.colorblind_strength.to_bits(),
            0,
            0,
            0,
        ];
        unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size[0] as f32,
                Height: self.size[1] as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            ctx.RSSetScissorRects(Some(&[RECT {
                left: 0,
                top: 0,
                right: self.size[0] as i32,
                bottom: self.size[1] as i32,
            }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.post_vs, None);
            ctx.PSSetShader(&self.post_ps, None);
            ctx.UpdateSubresource(&self.post_constants, 0, None, data.as_ptr().cast(), 0, 0);
            ctx.PSSetConstantBuffers(1, Some(&[Some(self.post_constants.clone())]));
            ctx.PSSetSamplers(
                0,
                Some(&[
                    Some(self.samplers[0].clone()),
                    Some(self.samplers[1].clone()),
                    Some(self.samplers[2].clone()),
                ]),
            );
            ctx.PSSetShaderResources(0, Some(&[Some(src_srv.clone())]));
            ctx.OMSetBlendState(&self.blends[UiBlendMode::Disable as usize], None, u32::MAX);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
        }
    }
    fn update_dynamic_buffer<T>(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        slot: &mut Option<(ID3D11Buffer, usize)>,
        items: &[T],
        bind: D3D11_BIND_FLAG,
    ) -> Result<ID3D11Buffer> {
        let len = std::mem::size_of_val(items);
        if len == 0 {
            return Err(invalid("empty geometry buffer"));
        }
        let needs_alloc = slot.as_ref().is_none_or(|(_, cap)| *cap < len);
        if needs_alloc {
            let cap = len.next_power_of_two().max(4096);
            let byte_width =
                u32::try_from(cap).map_err(|_| invalid("geometry buffer too large"))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: byte_width,
                BindFlags: bind.0 as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let buf = unsafe { created(|o| device.CreateBuffer(&desc, None, Some(o))) }?;
            *slot = Some((buf, cap));
        }
        let buf = slot.as_ref().expect("dynamic buffer initialized").0.clone();
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(
                items.as_ptr().cast::<u8>(),
                mapped.pData.cast::<u8>(),
                len,
            );
            context.Unmap(&buf, 0);
        }
        Ok(buf)
    }
    pub fn readback_rgba8(&mut self) -> Result<Vec<u8>> {
        let needs_alloc = self.staging.as_ref().is_none_or(|(_, sz)| *sz != self.size);
        if needs_alloc {
            let mut desc = texture_desc(self.size, DXGI_FORMAT_R8G8B8A8_UNORM)?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let tex = unsafe { created(|o| self.device.CreateTexture2D(&desc, None, Some(o))) }?;
            self.staging = Some((tex, self.size));
        }
        let staging = &self.staging.as_ref().expect("staging initialized").0;
        let pitch = self.size[0] as usize * 4;
        let mut bytes = vec![0; pitch * self.size[1] as usize];
        unsafe {
            self.context.CopyResource(staging, &self.target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (row, out) in bytes.chunks_exact_mut(pitch).enumerate() {
                let addr = mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize);
                out.copy_from_slice(std::slice::from_raw_parts(addr, pitch));
            }
            self.context.Unmap(staging, 0);
        }
        Ok(bytes)
    }
    pub fn save_png(&mut self, path: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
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
            // Non-blocking flip: the headed host loop paces frames at 60 FPS so the Win32
            // message pump never stalls on DWM VSync during drag/resize or occlusion.
            chain.Present(0, DXGI_PRESENT(0)).ok()
        }
    }
}

#[cfg(test)]
mod buffer_tests {
    use super::*;

    #[test]
    fn warp_reuses_geometry_buffers_until_each_capacity_is_exceeded() {
        let mut gpu = D3D11UiRenderer::new_warp([1, 1]).unwrap();
        let mut scene = FrameScene {
            vertices: vec![UiVertex::default(); 3],
            indices: vec![0, 1, 2],
            runs: vec![DrawRun {
                index_count: 3,
                scissor_rect: [0, 0, 1, 1],
                ..Default::default()
            }],
            ..Default::default()
        };
        gpu.render(&scene).unwrap();
        let first_vb = gpu.vb.as_ref().unwrap().0.clone();
        let first_ib = gpu.ib.as_ref().unwrap().0.clone();
        gpu.render(&scene).unwrap();
        assert_eq!(&gpu.vb.as_ref().unwrap().0, &first_vb);
        assert_eq!(&gpu.ib.as_ref().unwrap().0, &first_ib);
        scene.vertices.resize(128, UiVertex::default());
        gpu.render(&scene).unwrap();
        assert_ne!(&gpu.vb.as_ref().unwrap().0, &first_vb);
        assert_eq!(&gpu.ib.as_ref().unwrap().0, &first_ib);
        scene.indices.resize(2048, 0);
        gpu.render(&scene).unwrap();
        assert_ne!(&gpu.ib.as_ref().unwrap().0, &first_ib);
    }
}
