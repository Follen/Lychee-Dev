use super::*;

const ATLAS_PAGE_MIN: u32 = 1024;
const MAX_ATLAS_PAGES: usize = 16;

#[derive(Clone, Copy)]
struct Sprite {
    id: u32,
    uv: [f32; 4],
}

struct GpuAtlasPage {
    id: u32,
    size: [u32; 2],
    row: [u32; 2],
    row_height: u32,
    texture: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
}

impl GpuAtlasPage {
    fn new(
        device: &ID3D11Device,
        id: u32,
        min_size: [u32; 2],
        format: DXGI_FORMAT,
    ) -> Result<Self> {
        let size = min_size.map(|n| n.max(ATLAS_PAGE_MIN));
        let mut desc = texture_desc(size, format)?;
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        unsafe {
            let texture = created(|o| device.CreateTexture2D(&desc, None, Some(o)))?;
            let srv = created(|o| device.CreateShaderResourceView(&texture, None, Some(o)))?;
            Ok(Self {
                id,
                size,
                row: [0, 0],
                row_height: 0,
                texture,
                srv,
            })
        }
    }

    fn allocate(&mut self, [w, h]: [u32; 2]) -> Option<([u32; 2], Sprite)> {
        if w == 0 || h == 0 || w > self.size[0] {
            return None;
        }
        let mut x = self.row[0];
        let mut y = self.row[1];
        if x + w > self.size[0] {
            x = 0;
            y += self.row_height + 1;
        }
        if y + h > self.size[1] {
            return None;
        }
        if y != self.row[1] {
            self.row_height = 0;
        }
        self.row = [x + w + 1, y];
        self.row_height = self.row_height.max(h);
        let [pw, ph] = self.size.map(|v| v as f32);
        Some((
            [x, y],
            Sprite {
                id: self.id,
                uv: [
                    x as f32 / pw,
                    y as f32 / ph,
                    (x + w) as f32 / pw,
                    (y + h) as f32 / ph,
                ],
            },
        ))
    }
}

pub(super) struct TextAtlasCache {
    next_id: u32,
    glyph_pages: Vec<GpuAtlasPage>,
    glyph_srvs: HashMap<u32, ID3D11ShaderResourceView>,
    glyph_sprites: HashMap<(u64, bool), Sprite>,
    color_pages: Vec<GpuAtlasPage>,
    color_srvs: HashMap<u32, ID3D11ShaderResourceView>,
    color_sprites: HashMap<u64, Sprite>,
}

impl Default for TextAtlasCache {
    fn default() -> Self {
        Self {
            next_id: u32::MAX,
            glyph_pages: Vec::new(),
            glyph_srvs: HashMap::new(),
            glyph_sprites: HashMap::new(),
            color_pages: Vec::new(),
            color_srvs: HashMap::new(),
            color_sprites: HashMap::new(),
        }
    }
}

impl TextAtlasCache {
    pub(super) fn clear(&mut self) {
        self.next_id = u32::MAX;
        self.glyph_pages.clear();
        self.glyph_srvs.clear();
        self.glyph_sprites.clear();
        self.color_pages.clear();
        self.color_srvs.clear();
        self.color_sprites.clear();
    }

    pub(super) fn contains_id(&self, id: u32) -> bool {
        self.glyph_srvs.contains_key(&id) || self.color_srvs.contains_key(&id)
    }

    pub(super) fn glyph_srv(&self, id: u32) -> Option<&ID3D11ShaderResourceView> {
        self.glyph_srvs.get(&id)
    }

    pub(super) fn color_srv(&self, id: u32) -> Option<&ID3D11ShaderResourceView> {
        self.color_srvs.get(&id)
    }

    fn alloc_id(&mut self, reserved: &HashMap<u32, ID3D11ShaderResourceView>) -> Result<u32> {
        for _ in 0..4096 {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_sub(1);
            if !reserved.contains_key(&id) && !self.contains_id(id) {
                return Ok(id);
            }
        }
        Err(E_INVALIDARG.into())
    }

    fn upload_subbox(
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        [x, y]: [u32; 2],
        [w, h]: [u32; 2],
        pixels: &[u8],
        bpp: u32,
    ) {
        let bx = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + w,
            bottom: y + h,
            back: 1,
        };
        unsafe {
            context.UpdateSubresource(texture, 0, Some(&bx), pixels.as_ptr().cast(), w * bpp, 0);
        }
    }

    fn get_or_upload_glyph(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        reserved: &HashMap<u32, ID3D11ShaderResourceView>,
        key: (u64, bool),
        size: [u32; 2],
        pixels: &[u8],
    ) -> Result<Sprite> {
        if let Some(&sprite) = self.glyph_sprites.get(&key) {
            return Ok(sprite);
        }
        if let Some(page) = self.glyph_pages.last_mut()
            && let Some((pos, sprite)) = page.allocate(size)
        {
            Self::upload_subbox(context, &page.texture, pos, size, pixels, 1);
            self.glyph_sprites.insert(key, sprite);
            return Ok(sprite);
        }
        if self.glyph_pages.len() >= MAX_ATLAS_PAGES {
            self.glyph_pages.clear();
            self.glyph_srvs.clear();
            self.glyph_sprites.clear();
        }
        let id = self.alloc_id(reserved)?;
        let mut page = GpuAtlasPage::new(device, id, size, DXGI_FORMAT_R8_UNORM)?;
        let (pos, sprite) = page.allocate(size).ok_or(E_INVALIDARG)?;
        Self::upload_subbox(context, &page.texture, pos, size, pixels, 1);
        self.glyph_srvs.insert(id, page.srv.clone());
        self.glyph_pages.push(page);
        self.glyph_sprites.insert(key, sprite);
        Ok(sprite)
    }

    fn get_or_upload_color(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        reserved: &HashMap<u32, ID3D11ShaderResourceView>,
        atlas_id: u64,
        size: [u32; 2],
        pixels: &[u8],
    ) -> Result<Sprite> {
        if let Some(&sprite) = self.color_sprites.get(&atlas_id) {
            return Ok(sprite);
        }
        if let Some(page) = self.color_pages.last_mut()
            && let Some((pos, sprite)) = page.allocate(size)
        {
            Self::upload_subbox(context, &page.texture, pos, size, pixels, 4);
            self.color_sprites.insert(atlas_id, sprite);
            return Ok(sprite);
        }
        if self.color_pages.len() >= MAX_ATLAS_PAGES {
            self.color_pages.clear();
            self.color_srvs.clear();
            self.color_sprites.clear();
        }
        let id = self.alloc_id(reserved)?;
        let mut page = GpuAtlasPage::new(device, id, size, DXGI_FORMAT_R8G8B8A8_UNORM)?;
        let (pos, sprite) = page.allocate(size).ok_or(E_INVALIDARG)?;
        Self::upload_subbox(context, &page.texture, pos, size, pixels, 4);
        self.color_srvs.insert(id, page.srv.clone());
        self.color_pages.push(page);
        self.color_sprites.insert(atlas_id, sprite);
        Ok(sprite)
    }
}

impl D3D11UiRenderer {
    pub(super) fn prepare_text(&mut self, src: &FrameScene) -> Result<Option<FrameScene>> {
        if src.text.is_empty() {
            return Ok(None);
        }
        let engine = self
            .text
            .as_ref()
            .ok_or_else(|| invalid("text draw requires a loaded font"))?;
        if src.text.iter().any(|r| r.before_run > src.runs.len()) {
            return Err(invalid("text draw order outside geometry runs"));
        }
        let mut scene = FrameScene {
            vertices: src.vertices.clone(),
            indices: src.indices.clone(),
            clear: src.clear,
            post_process: src.post_process,
            ..Default::default()
        };
        let mut ordered: Vec<_> = src.text.iter().collect();
        ordered.sort_by_key(|r| r.before_run);
        let mut text = ordered.into_iter().peekable();
        for index in 0..=src.runs.len() {
            while let Some(run) = text.next_if(|r| r.before_run == index) {
                let atlas = engine.rasterize_cached(run)?;
                let size = atlas.size.map(|n| n as f32);
                let pos = [
                    (run.origin[0] + atlas.offset[0]).round(),
                    (run.origin[1] + atlas.offset[1]).round(),
                ];
                let has_shadow = run.shadow_color[3] > 0.
                    && (run.shadow_offset[0] != 0. || run.shadow_offset[1] != 0.);
                let need_ink = has_shadow || atlas.rgba.is_none();
                let ink = if need_ink {
                    Some(self.text_atlases.get_or_upload_glyph(
                        &self.device,
                        &self.context,
                        &self.textures,
                        (atlas.id, false),
                        atlas.size,
                        &atlas.coverage,
                    )?)
                } else {
                    None
                };
                if has_shadow {
                    quad(
                        &mut scene,
                        ink.unwrap(),
                        [pos[0] + run.shadow_offset[0], pos[1] + run.shadow_offset[1]],
                        size,
                        run.shadow_color,
                        run.scissor_rect,
                    )?;
                }
                if let Some(ref stroke) = atlas.stroke {
                    let sprite = self.text_atlases.get_or_upload_glyph(
                        &self.device,
                        &self.context,
                        &self.textures,
                        (atlas.id, true),
                        atlas.size,
                        stroke,
                    )?;
                    quad(
                        &mut scene,
                        sprite,
                        pos,
                        size,
                        [0., 0., 0., run.color[3]],
                        run.scissor_rect,
                    )?;
                }
                if let Some(pixels) = &atlas.rgba {
                    let sprite = self.text_atlases.get_or_upload_color(
                        &self.device,
                        &self.context,
                        &self.textures,
                        atlas.id,
                        atlas.size,
                        pixels,
                    )?;
                    quad(&mut scene, sprite, pos, size, [1.; 4], run.scissor_rect)?;
                } else {
                    quad(
                        &mut scene,
                        ink.unwrap(),
                        pos,
                        size,
                        run.color,
                        run.scissor_rect,
                    )?;
                }
                for (icon, offset) in &atlas.icons {
                    if !self.textures.contains_key(&icon.texture_srv_id) {
                        return Err(invalid("missing inline icon texture"));
                    }
                    quad(
                        &mut scene,
                        Sprite {
                            id: icon.texture_srv_id,
                            uv: icon.uv_rect,
                        },
                        [run.origin[0] + offset[0], run.origin[1] + offset[1]],
                        icon.size,
                        [1.; 4],
                        run.scissor_rect,
                    )?;
                }
            }
            if let Some(run) = src.runs.get(index) {
                scene.runs.push(run.clone());
            }
        }
        Ok(Some(scene))
    }
}

fn quad(
    scene: &mut FrameScene,
    sprite: Sprite,
    pos: [f32; 2],
    size: [f32; 2],
    color: [f32; 4],
    clip: [i32; 4],
) -> Result<()> {
    let start = u32::try_from(scene.vertices.len()).map_err(|_| E_INVALIDARG)?;
    let index_start = u32::try_from(scene.indices.len()).map_err(|_| E_INVALIDARG)?;
    start.checked_add(3).ok_or(E_INVALIDARG)?;
    index_start.checked_add(6).ok_or(E_INVALIDARG)?;
    for uv in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]] {
        scene.vertices.push(UiVertex {
            position: [pos[0] + uv[0] * size[0], pos[1] + uv[1] * size[1]],
            uv,
            uv_rect: sprite.uv,
            local_uv: uv,
            color,
            ..Default::default()
        });
    }
    scene.indices.extend([0, 1, 2, 0, 2, 3].map(|i| start + i));
    // Merge adjacent text quads that share the same atlas page and clip rectangle.
    if let Some(last) = scene.runs.last_mut()
        && last.index_start + last.index_count == index_start
        && last.blend_mode == UiBlendMode::Blend
        && last.scissor_rect == clip
        && last.address_mode == TexAddressMode::Clamp
        && last.texture_srv_id == Some(sprite.id)
        && last.mask0_srv_id.is_none()
        && last.mask1_srv_id.is_none()
        && last.mask2_srv_id.is_none()
        && last.filter_mode == TexFilterMode::Trilinear
        && last.wrap_u == TexWrapMode::Clamp
        && last.wrap_v == TexWrapMode::Clamp
    {
        last.index_count += 6;
        return Ok(());
    }
    scene.runs.push(DrawRun {
        index_start,
        index_count: 6,
        blend_mode: UiBlendMode::Blend,
        scissor_rect: clip,
        address_mode: TexAddressMode::Clamp,
        texture_srv_id: Some(sprite.id),
        ..Default::default()
    });
    Ok(())
}
