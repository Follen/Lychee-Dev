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

#[derive(Default)]
struct AtlasPages<K> {
    pages: Vec<GpuAtlasPage>,
    views: HashMap<u32, ID3D11ShaderResourceView>,
    sprites: HashMap<K, Sprite>,
}

impl<K: Eq + std::hash::Hash> AtlasPages<K> {
    fn clear(&mut self) {
        self.pages.clear();
        self.views.clear();
        self.sprites.clear();
    }

    fn sprite(
        &mut self,
        key: K,
        upload: &AtlasUpload<'_>,
        format: DXGI_FORMAT,
        other_views: &HashMap<u32, ID3D11ShaderResourceView>,
        next_id: &mut u32,
    ) -> Result<Sprite> {
        if let Some(&sprite) = self.sprites.get(&key) {
            return Ok(sprite);
        }
        let (page, pos, sprite) = if let Some(page) = self.pages.last_mut()
            && let Some((pos, sprite)) = page.allocate(upload.size)
        {
            (page, pos, sprite)
        } else {
            if self.pages.len() >= MAX_ATLAS_PAGES {
                self.clear();
            }
            let id = (0..4096)
                .find_map(|_| {
                    let id = *next_id;
                    *next_id = id.wrapping_sub(1);
                    (!upload.reserved.contains_key(&id)
                        && !self.views.contains_key(&id)
                        && !other_views.contains_key(&id))
                    .then_some(id)
                })
                .ok_or(E_INVALIDARG)?;
            let mut page = GpuAtlasPage::new(upload.device, id, upload.size, format)?;
            let (pos, sprite) = page.allocate(upload.size).ok_or(E_INVALIDARG)?;
            self.views.insert(id, page.srv.clone());
            (self.pages.push_mut(page), pos, sprite)
        };
        let bpp = if format == DXGI_FORMAT_R8_UNORM { 1 } else { 4 };
        upload_subbox(
            upload.context,
            &page.texture,
            pos,
            upload.size,
            upload.pixels,
            bpp,
        );
        self.sprites.insert(key, sprite);
        Ok(sprite)
    }
}

struct AtlasUpload<'a> {
    device: &'a ID3D11Device,
    context: &'a ID3D11DeviceContext,
    reserved: &'a HashMap<u32, ID3D11ShaderResourceView>,
    size: [u32; 2],
    pixels: &'a [u8],
}

pub(super) struct TextAtlasCache {
    next_id: u32,
    glyph: AtlasPages<(u64, bool)>,
    color: AtlasPages<u64>,
}

impl Default for TextAtlasCache {
    fn default() -> Self {
        Self {
            next_id: u32::MAX,
            glyph: AtlasPages::default(),
            color: AtlasPages::default(),
        }
    }
}

impl TextAtlasCache {
    pub(super) fn clear(&mut self) {
        self.next_id = u32::MAX;
        self.glyph.clear();
        self.color.clear();
    }

    pub(super) fn contains_id(&self, id: u32) -> bool {
        self.glyph.views.contains_key(&id) || self.color.views.contains_key(&id)
    }

    pub(super) fn glyph_srv(&self, id: u32) -> Option<&ID3D11ShaderResourceView> {
        self.glyph.views.get(&id)
    }

    pub(super) fn color_srv(&self, id: u32) -> Option<&ID3D11ShaderResourceView> {
        self.color.views.get(&id)
    }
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

impl D3D11UiRenderer {
    pub(super) fn prepare_text(&mut self, src: &FrameScene, scene: &mut FrameScene) -> Result<()> {
        let engine = self
            .text
            .as_ref()
            .ok_or_else(|| invalid("text draw requires a loaded font"))?;
        if src.text.iter().any(|r| r.before_run > src.runs.len()) {
            return Err(invalid("text draw order outside geometry runs"));
        }
        scene.clear = src.clear;
        scene.post_process = src.post_process;
        scene.vertices.clone_from(&src.vertices);
        scene.indices.clone_from(&src.indices);
        scene.runs.clear();
        self.text_order.clear();
        self.text_order.extend(0..src.text.len());
        if !src.text.is_sorted_by_key(|r| r.before_run) {
            self.text_order
                .sort_unstable_by_key(|&i| (src.text[i].before_run, i));
        }
        let mut text = self.text_order.iter().map(|&i| &src.text[i]).peekable();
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
                let upload = |pixels| AtlasUpload {
                    device: &self.device,
                    context: &self.context,
                    reserved: &self.textures,
                    size: atlas.size,
                    pixels,
                };
                let cache = &mut self.text_atlases;
                let need_ink = has_shadow || atlas.rgba.is_none();
                let ink = if need_ink {
                    Some(cache.glyph.sprite(
                        (atlas.id, false),
                        &upload(&atlas.coverage),
                        DXGI_FORMAT_R8_UNORM,
                        &cache.color.views,
                        &mut cache.next_id,
                    )?)
                } else {
                    None
                };
                if has_shadow {
                    quad(
                        scene,
                        ink.unwrap(),
                        [pos[0] + run.shadow_offset[0], pos[1] + run.shadow_offset[1]],
                        size,
                        run.shadow_color,
                        run.scissor_rect,
                    )?;
                }
                if let Some(ref stroke) = atlas.stroke {
                    let sprite = cache.glyph.sprite(
                        (atlas.id, true),
                        &upload(stroke),
                        DXGI_FORMAT_R8_UNORM,
                        &cache.color.views,
                        &mut cache.next_id,
                    )?;
                    quad(
                        scene,
                        sprite,
                        pos,
                        size,
                        [0., 0., 0., run.color[3]],
                        run.scissor_rect,
                    )?;
                }
                if let Some(pixels) = &atlas.rgba {
                    let sprite = cache.color.sprite(
                        atlas.id,
                        &upload(pixels),
                        DXGI_FORMAT_R8G8B8A8_UNORM,
                        &cache.glyph.views,
                        &mut cache.next_id,
                    )?;
                    quad(scene, sprite, pos, size, [1.; 4], run.scissor_rect)?;
                } else {
                    quad(scene, ink.unwrap(), pos, size, run.color, run.scissor_rect)?;
                }
                for (icon, offset) in &atlas.icons {
                    if !self.textures.contains_key(&icon.texture_srv_id) {
                        return Err(invalid("missing inline icon texture"));
                    }
                    quad(
                        scene,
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
        Ok(())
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
