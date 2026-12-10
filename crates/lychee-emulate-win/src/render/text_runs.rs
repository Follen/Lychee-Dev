use super::*;

pub(super) struct ExpandedFrame {
    pub scene: FrameScene,
    pub colored: HashMap<u32, ID3D11ShaderResourceView>,
    pub atlases: HashMap<u32, ID3D11ShaderResourceView>,
}

#[derive(Clone, Copy)]
struct Sprite {
    id: u32,
    uv: [f32; 4],
}
struct Page {
    id: u32,
    size: [u32; 2],
    row: [u32; 2],
    row_height: u32,
    coverage: Vec<u8>,
}
impl Page {
    fn new(id: u32, mask: [u32; 2]) -> Self {
        let size = mask.map(|n| n.max(512));
        Self {
            id,
            size,
            row: [0, 0],
            row_height: 0,
            coverage: vec![0; size[0] as usize * size[1] as usize],
        }
    }
    fn insert(&mut self, [w, h]: [u32; 2], pixels: &[u8]) -> Option<Sprite> {
        if w > self.size[0] {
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
        let stride = self.size[0] as usize;
        for (n, row) in pixels.chunks_exact(w as usize).enumerate() {
            let at = (y as usize + n) * stride + x as usize;
            self.coverage[at..at + row.len()].copy_from_slice(row);
        }
        self.row = [x + w + 1, y];
        self.row_height = self.row_height.max(h);
        let [pw, ph] = self.size.map(|v| v as f32);
        Some(Sprite {
            id: self.id,
            uv: [
                x as f32 / pw,
                y as f32 / ph,
                (x + w) as f32 / pw,
                (y + h) as f32 / ph,
            ],
        })
    }
}

impl D3D11UiRenderer {
    pub(super) fn prepare_text(&self, src: &FrameScene) -> Result<Option<ExpandedFrame>> {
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
            ..Default::default()
        };
        let mut pages = Vec::<Page>::new();
        let free_ids = std::cell::RefCell::new(
            (0..=u32::MAX)
                .rev()
                .filter(|id| !self.textures.contains_key(id)),
        );
        let mut colored = HashMap::new();
        let mut pack = |size, mask: &[u8]| -> Result<Sprite> {
            if let Some(sprite) = pages.last_mut().and_then(|p| p.insert(size, mask)) {
                return Ok(sprite);
            }
            let mut page = Page::new(free_ids.borrow_mut().next().ok_or(E_INVALIDARG)?, size);
            let sprite = page.insert(size, mask).ok_or(E_INVALIDARG)?;
            pages.push(page);
            Ok(sprite)
        };
        let mut ordered: Vec<_> = src.text.iter().collect();
        ordered.sort_by_key(|r| r.before_run);
        let mut text = ordered.into_iter().peekable();
        for index in 0..=src.runs.len() {
            while let Some(run) = text.next_if(|r| r.before_run == index) {
                let atlas = engine.rasterize_cached(run)?;
                let ink = pack(atlas.size, &atlas.coverage)?;
                let size = atlas.size.map(|n| n as f32);
                let pos = [
                    (run.origin[0] + atlas.offset[0]).round(),
                    (run.origin[1] + atlas.offset[1]).round(),
                ];
                if run.shadow_color[3] > 0.
                    && (run.shadow_offset[0] != 0. || run.shadow_offset[1] != 0.)
                {
                    quad(
                        &mut scene,
                        ink,
                        [pos[0] + run.shadow_offset[0], pos[1] + run.shadow_offset[1]],
                        size,
                        run.shadow_color,
                        run.scissor_rect,
                    )?;
                }
                if let Some(ref stroke) = atlas.stroke {
                    quad(
                        &mut scene,
                        pack(atlas.size, stroke)?,
                        pos,
                        size,
                        [0., 0., 0., run.color[3]],
                        run.scissor_rect,
                    )?;
                }
                if let Some(pixels) = &atlas.rgba {
                    let id = free_ids.borrow_mut().next().ok_or(E_INVALIDARG)?;
                    let view = self.upload_mips(
                        &TextureMips {
                            size: atlas.size,
                            levels: vec![pixels.clone()],
                        },
                        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                        1,
                        4,
                    )?;
                    colored.insert(id, view);
                    quad(
                        &mut scene,
                        Sprite {
                            id,
                            uv: [0., 0., 1., 1.],
                        },
                        pos,
                        size,
                        [1.; 4],
                        run.scissor_rect,
                    )?;
                } else {
                    quad(&mut scene, ink, pos, size, run.color, run.scissor_rect)?;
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
        let mut atlases = HashMap::new();
        for page in pages {
            let view = self.upload_mips(
                &TextureMips {
                    size: page.size,
                    levels: vec![page.coverage],
                },
                DXGI_FORMAT_R8_UNORM,
                1,
                1,
            )?;
            atlases.insert(page.id, view);
        }
        Ok(Some(ExpandedFrame {
            scene,
            atlases,
            colored,
        }))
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
    scene.runs.push(DrawRun {
        index_start,
        index_count: 6,
        blend_mode: UiBlendMode::Blend,
        scissor_rect: clip,
        address_mode: TexAddressMode::Clamp,
        texture_srv_id: Some(sprite.id),
        mask0_srv_id: None,
        mask1_srv_id: None,
    });
    Ok(())
}
