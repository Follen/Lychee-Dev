//! DirectWrite shapes and wraps text from an in-memory font collection.
//! A software Direct2D target produces one coverage value per pixel.
use crate::scene::{FontOutline, InlineIcon, TextDrawRun};
use lychee_emulate::widget::{FxHashMap, TextJustify};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, VecDeque},
    ffi::c_void,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_ATLAS_ID: AtomicU64 = AtomicU64::new(1);
use windows::{
    Win32::{
        Foundation::{BOOL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::*,
        },
        System::Com::*,
    },
    core::{Error, IUnknown, Interface, PCWSTR, Result, implement, w},
};

struct Apartment(bool, PhantomData<Rc<()>>);
impl Apartment {
    fn enter() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr != RPC_E_CHANGED_MODE {
            hr.ok()?;
        }
        Ok(Self(hr.is_ok(), PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct TextCacheKey<'a> {
    font_key: Cow<'a, str>,
    text: Cow<'a, str>,
    style: TextStyleKey,
}

#[derive(Hash, PartialEq, Eq)]
struct IconKey {
    utf16_index: u32,
    size: [u32; 2],
    uv_rect: [u32; 4],
    texture: u32,
}

#[derive(Default, Hash, PartialEq, Eq)]
struct TextStyleKey {
    size_bits: u32,
    wrap_bits: u32,
    word_wrap: bool,
    max_lines: u32,
    truncate_ellipsis: bool,
    justify_h: TextJustify,
    spacing_bits: u32,
    outline: u8,
    monochrome: bool,
    base_color_bits: [u32; 4],
    color_spans: Vec<(u32, u32, [u32; 4])>,
    icons: Vec<IconKey>,
}

impl<'a> TextCacheKey<'a> {
    fn from_run(run: &'a TextDrawRun) -> Self {
        Self {
            font_key: Cow::Borrowed(&run.font_key),
            text: Cow::Borrowed(&run.text),
            style: TextStyleKey {
                size_bits: run.size.to_bits(),
                wrap_bits: run.wrap_width.to_bits(),
                word_wrap: run.word_wrap,
                max_lines: run.max_lines,
                truncate_ellipsis: run.truncate_ellipsis,
                justify_h: run.justify_h,
                spacing_bits: run.line_spacing.to_bits(),
                outline: run.outline as u8,
                monochrome: run.monochrome,
                base_color_bits: if run.color_spans.is_empty() {
                    [0; 4]
                } else {
                    run.color.map(f32::to_bits)
                },
                color_spans: run
                    .color_spans
                    .iter()
                    .map(|s| (s.start, s.length, s.color.map(f32::to_bits)))
                    .collect(),
                icons: run
                    .inline_icons
                    .iter()
                    .map(|i| IconKey {
                        utf16_index: i.utf16_index,
                        size: i.size.map(f32::to_bits),
                        uv_rect: i.uv_rect.map(f32::to_bits),
                        texture: i.texture_srv_id,
                    })
                    .collect(),
            },
        }
    }

    fn from_request(req: &lychee_emulate::TextMeasureRequest<'a>) -> Self {
        Self {
            font_key: Cow::Borrowed(req.font_key),
            text: Cow::Borrowed(req.text),
            style: TextStyleKey {
                size_bits: req.font_height.max(1.).to_bits(),
                wrap_bits: req.max_width.unwrap_or(1e7).max(1.).to_bits(),
                word_wrap: req.word_wrap && req.max_width.is_some(),
                justify_h: if req.max_width.is_some() {
                    req.justify_h
                } else {
                    TextJustify::Left
                },
                spacing_bits: req.line_spacing.to_bits(),
                icons: req
                    .inline_icons
                    .iter()
                    .map(|i| IconKey {
                        utf16_index: i.utf16_index,
                        size: [i.width.to_bits(), i.height.to_bits()],
                        uv_rect: [0; 4],
                        texture: 0,
                    })
                    .collect(),
                ..TextStyleKey::default()
            },
        }
    }

    fn into_owned(self) -> TextCacheKey<'static> {
        TextCacheKey {
            font_key: Cow::Owned(self.font_key.into_owned()),
            text: Cow::Owned(self.text.into_owned()),
            style: self.style,
        }
    }
}

const RUN_CACHE_LIMIT: usize = 4096;

struct RunCache<T> {
    entries: FxHashMap<Rc<TextCacheKey<'static>>, T>,
    insertion_order: VecDeque<Rc<TextCacheKey<'static>>>,
}

impl<T> Default for RunCache<T> {
    fn default() -> Self {
        Self {
            entries: FxHashMap::default(),
            insertion_order: VecDeque::new(),
        }
    }
}

impl<T: Clone> RunCache<T> {
    fn resolve(
        &mut self,
        key: TextCacheKey<'_>,
        build: impl FnOnce(&TextCacheKey<'_>) -> Result<T>,
    ) -> Result<T> {
        if let Some(value) = self.entries.get(&key) {
            return Ok(value.clone());
        }
        let value = build(&key)?;
        if self.entries.len() == RUN_CACHE_LIMIT
            && let Some(oldest) = self.insertion_order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        let key = Rc::new(key.into_owned());
        self.insertion_order.push_back(Rc::clone(&key));
        self.entries.insert(key, value.clone());
        Ok(value)
    }
}

struct ScratchSurface {
    size: [u32; 2],
    bitmap: IWICBitmap,
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
}

pub struct TextEngine {
    fonts: HashMap<String, (Vec<u16>, IDWriteFontCollection1)>,
    metrics_cache: RefCell<RunCache<TextMetrics>>,
    raster_cache: RefCell<RunCache<Arc<GlyphAtlas>>>,
    scratch: RefCell<Option<ScratchSurface>>,
    fallback: Option<IDWriteFontFallback>,
    crisp_params: IDWriteRenderingParams,
    loader: IDWriteInMemoryFontFileLoader,
    factory: IDWriteFactory5,
    d2d: ID2D1Factory,
    wic: IWICImagingFactory,
    _apartment: Apartment,
}
#[derive(Debug, Clone, Copy)]
pub struct TextMetrics {
    pub advance: f32,
    pub width: f32,
    pub height: f32,
    pub ink_top: f32,
    pub ink_bottom: f32,
    pub lines: u32,
    pub baseline: f32,
}
#[derive(Debug)]
pub struct GlyphAtlas {
    pub id: u64,
    pub size: [u32; 2],
    pub coverage: Vec<u8>,
    pub rgba: Option<Vec<u8>>,
    pub stroke: Option<Vec<u8>>,
    pub offset: [f32; 2],
    pub icons: Vec<(InlineIcon, [f32; 2])>,
}

#[implement(IDWriteInlineObject)]
struct IconSlot([f32; 2]);
impl IDWriteInlineObject_Impl for IconSlot_Impl {
    fn Draw(
        &self,
        _: *const c_void,
        _: Option<&IDWriteTextRenderer>,
        _: f32,
        _: f32,
        _: BOOL,
        _: BOOL,
        _: Option<&IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(DWRITE_INLINE_OBJECT_METRICS {
            width: self.0[0],
            height: self.0[1],
            baseline: self.0[1],
            supportsSideways: false.into(),
        })
    }
    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(Default::default())
    }
    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        unsafe {
            *before = DWRITE_BREAK_CONDITION_NEUTRAL;
            *after = DWRITE_BREAK_CONDITION_NEUTRAL;
        }
        Ok(())
    }
}
impl TextEngine {
    pub fn new() -> Result<Self> {
        let apartment = Apartment::enter()?;
        unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let loader = factory.CreateInMemoryFontFileLoader()?;
            let wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            factory.RegisterFontFileLoader(&loader)?;
            let crisp_params = factory
                .CreateCustomRenderingParams(
                    1.0,
                    0.0,
                    0.0,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                    DWRITE_GRID_FIT_MODE_DISABLED,
                )?
                .cast()?;
            Ok(Self {
                fonts: HashMap::new(),
                metrics_cache: RefCell::default(),
                raster_cache: RefCell::default(),
                scratch: RefCell::new(None),
                fallback: None,
                crisp_params,
                loader,
                factory,
                d2d,
                wic,
                _apartment: apartment,
            })
        }
    }
    fn font_collection(&self, bytes: &[u8]) -> Result<(Vec<u16>, IDWriteFontCollection1)> {
        let size = bytes
            .len()
            .try_into()
            .map_err(|_| Error::from(E_INVALIDARG))?;
        unsafe {
            // A null owner requests DirectWrite's own copy of the bytes.
            let file = self.loader.CreateInMemoryFontFileReference(
                &self.factory,
                bytes.as_ptr().cast(),
                size,
                None,
            )?;
            let builder = self.factory.CreateFontSetBuilder()?;
            builder.AddFontFile(&file)?;
            let collection = self
                .factory
                .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?;
            let names = collection.GetFontFamily(0)?.GetFamilyNames()?;
            let mut family = vec![0; names.GetStringLength(0)? as usize + 1];
            names.GetString(0, &mut family)?;
            Ok((family, collection))
        }
    }
    pub fn load_font(&mut self, key: &str, bytes: &[u8]) -> Result<()> {
        let font = self.font_collection(bytes)?;
        self.fonts.insert(key.to_owned(), font);
        *self.metrics_cache.get_mut() = RunCache::default();
        *self.raster_cache.get_mut() = RunCache::default();
        Ok(())
    }
    pub fn set_fallback_font(&mut self, bytes: &[u8]) -> Result<()> {
        let (family, collection) = self.font_collection(bytes)?;
        unsafe {
            let builder = self.factory.CreateFontFallbackBuilder()?;
            let base: IDWriteFontCollection = collection.cast()?;
            builder.AddMapping(
                &[DWRITE_UNICODE_RANGE {
                    first: 0,
                    last: 0x10ffff,
                }],
                &[family.as_ptr()],
                &base,
                PCWSTR::null(),
                PCWSTR::null(),
                1.,
            )?;
            builder.AddMappings(&self.factory.GetSystemFontFallback()?)?;
            self.fallback = Some(builder.CreateFontFallback()?);
        }
        *self.metrics_cache.get_mut() = RunCache::default();
        *self.raster_cache.get_mut() = RunCache::default();
        Ok(())
    }
    fn layout(&self, run: &TextDrawRun) -> Result<(IDWriteTextLayout, TextMetrics)> {
        let (family, collection) = self
            .fonts
            .get(&run.font_key)
            .ok_or_else(|| Error::new(E_INVALIDARG, "unknown font key"))?;
        let utf16: Vec<_> = run.text.encode_utf16().collect();
        if !run.size.is_finite()
            || run.size <= 0.
            || !run.wrap_width.is_finite()
            || run.wrap_width <= 0.
            || !run.line_spacing.is_finite()
        {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            let base: IDWriteFontCollection = collection.cast()?;
            let format = self.factory.CreateTextFormat(
                PCWSTR(family.as_ptr()),
                &base,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                run.size,
                w!("zh-CN"),
            )?;
            if let Some(fallback) = &self.fallback {
                format
                    .cast::<IDWriteTextFormat1>()?
                    .SetFontFallback(fallback)?;
            }
            let wrapping = if run.word_wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            };
            format.SetWordWrapping(wrapping)?;
            if run.truncate_ellipsis {
                let sign = self.factory.CreateEllipsisTrimmingSign(&format)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                format.SetTrimming(&trimming, &sign)?;
            }
            format.SetTextAlignment(match run.justify_h {
                TextJustify::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextJustify::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextJustify::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let layout = self
                .factory
                .CreateTextLayout(&utf16, &format, run.wrap_width, 1e7)?;
            for slot in &run.inline_icons {
                if utf16.get(slot.utf16_index as usize) != Some(&0xfffc)
                    || slot.size.iter().any(|n| !n.is_finite() || *n <= 0.)
                {
                    return Err(Error::new(E_INVALIDARG, "invalid inline icon slot"));
                }
                let object: IDWriteInlineObject = IconSlot(slot.size).into();
                layout.SetInlineObject(
                    &object,
                    DWRITE_TEXT_RANGE {
                        startPosition: slot.utf16_index,
                        length: 1,
                    },
                )?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let mut lines = vec![DWRITE_LINE_METRICS::default(); m.lineCount as usize];
            layout.GetLineMetrics(Some(&mut lines), &mut 0)?;
            let mut baseline = lines.first().map_or(0., |line| line.baseline);
            let mut uniform_step = None;
            if run.line_spacing > 0. && lines.len() > 1 {
                baseline = lines.iter().map(|l| l.baseline).fold(0., f32::max);
                let descent = lines
                    .iter()
                    .map(|l| l.height - l.baseline)
                    .fold(0., f32::max);
                let step = baseline + descent + run.line_spacing;
                uniform_step = Some(step);
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, step, baseline)?;
                layout.GetMetrics(&mut m)?;
                // FontString spacing separates baselines. The last line has no following gap.
                m.height -= run.line_spacing;
            }
            if run.max_lines > 0 && lines.len() > run.max_lines as usize {
                let keep = run.max_lines as usize;
                m.height = if let Some(step) = uniform_step {
                    (step * keep as f32 - run.line_spacing).max(1.)
                } else {
                    lines[..keep].iter().map(|l| l.height).sum::<f32>().max(1.)
                };
                m.lineCount = run.max_lines;
            }
            let box_height = m.height.max(1.);
            layout.SetMaxHeight(box_height)?;
            let over = layout.GetOverhangMetrics()?;
            Ok((
                layout,
                TextMetrics {
                    advance: m.widthIncludingTrailingWhitespace,
                    width: m.width,
                    height: m.height,
                    ink_top: -over.top,
                    ink_bottom: box_height + over.bottom,
                    lines: m.lineCount,
                    baseline,
                },
            ))
        }
    }
    pub fn measure_text(&self, run: &TextDrawRun) -> Result<TextMetrics> {
        self.metrics_cache
            .borrow_mut()
            .resolve(TextCacheKey::from_run(run), |_| Ok(self.layout(run)?.1))
    }
    pub(crate) fn rasterize_cached(&self, run: &TextDrawRun) -> Result<Arc<GlyphAtlas>> {
        self.raster_cache
            .borrow_mut()
            .resolve(TextCacheKey::from_run(run), |_| {
                self.rasterize(run).map(Arc::new)
            })
    }
    pub fn rasterize(&self, run: &TextDrawRun) -> Result<GlyphAtlas> {
        let (layout, m) = self.layout(run)?;
        let radius = match run.outline {
            FontOutline::None => 0,
            FontOutline::Outline => 1,
            FontOutline::ThickOutline => 2,
        };
        unsafe {
            let over = layout.GetOverhangMetrics()?;
            let pad = radius as f32 + 1.;
            // Overhangs are signed distances from the layout box, including alignment.
            let x = pad + over.left.ceil();
            let y = pad + over.top.max(0.).ceil();
            let ink_right = if run.truncate_ellipsis {
                (run.wrap_width + over.right).min(run.wrap_width + 1.)
            } else {
                run.wrap_width + over.right
            };
            let width = (x + ink_right + pad).ceil().max(1.) as u32;
            let clip_bottom = if run.max_lines > 0 {
                m.height + 1.
            } else {
                m.height + over.bottom.max(0.)
            };
            let height = (y + clip_bottom + pad).ceil().max(1.) as u32;
            if width > 16384 || height > 16384 || width as u64 * height as u64 > 32 * 1024 * 1024 {
                return Err(Error::new(
                    E_INVALIDARG,
                    "text atlas exceeds texture bounds",
                ));
            }
            let mut scratch_ref = self.scratch.borrow_mut();
            let needs_alloc = match scratch_ref.as_ref() {
                Some(s) => s.size[0] < width || s.size[1] < height,
                None => true,
            };
            if needs_alloc {
                let sw = width
                    .max(scratch_ref.as_ref().map_or(1024, |s| s.size[0]))
                    .min(16384);
                let sh = height
                    .max(scratch_ref.as_ref().map_or(256, |s| s.size[1]))
                    .min(16384);
                let bitmap = self.wic.CreateBitmap(
                    sw,
                    sh,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?;
                let target = self.d2d.CreateWicBitmapRenderTarget(
                    &bitmap,
                    &D2D1_RENDER_TARGET_PROPERTIES {
                        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                        ..Default::default()
                    },
                )?;
                let brush = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.,
                        g: 1.,
                        b: 1.,
                        a: 1.,
                    },
                    None,
                )?;
                *scratch_ref = Some(ScratchSurface {
                    size: [sw, sh],
                    bitmap,
                    target,
                    brush,
                });
            }
            let surface = scratch_ref.as_ref().expect("scratch surface initialized");
            if run.monochrome {
                surface.target.SetTextRenderingParams(None);
                surface
                    .target
                    .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_ALIASED);
            } else {
                surface.target.SetTextRenderingParams(&self.crisp_params);
                surface
                    .target
                    .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            }
            let brush_color = |[r, g, b, a]: [f32; 4]| D2D1_COLOR_F { r, g, b, a };
            let foreground = if run.color_spans.is_empty() {
                surface.brush.clone()
            } else {
                for span in &run.color_spans {
                    let tint = surface
                        .target
                        .CreateSolidColorBrush(&brush_color(span.color), None)?;
                    layout.SetDrawingEffect(
                        &tint,
                        DWRITE_TEXT_RANGE {
                            startPosition: span.start,
                            length: span.length,
                        },
                    )?;
                }
                surface
                    .target
                    .CreateSolidColorBrush(&brush_color(run.color), None)?
            };
            surface.target.BeginDraw();
            surface.target.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: 0.,
                    top: 0.,
                    right: width as f32,
                    bottom: height as f32,
                },
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            surface.target.Clear(Some(&D2D1_COLOR_F::default()));
            let draw_options = if run.truncate_ellipsis || run.max_lines > 0 {
                D2D1_DRAW_TEXT_OPTIONS_CLIP
            } else {
                D2D1_DRAW_TEXT_OPTIONS_NONE
            };
            surface.target.DrawTextLayout(
                D2D_POINT_2F { x, y },
                &layout,
                &foreground,
                draw_options,
            );
            surface.target.PopAxisAlignedClip();
            surface.target.EndDraw(None, None)?;
            let mut bgra = vec![0; width as usize * height as usize * 4];
            let copy_rect = WICRect {
                X: 0,
                Y: 0,
                Width: width as i32,
                Height: height as i32,
            };
            surface
                .bitmap
                .CopyPixels(&copy_rect, width * 4, &mut bgra)?;
            let coverage: Vec<_> = bgra.as_chunks::<4>().0.iter().map(|px| px[3]).collect();
            let stroke =
                (radius > 0).then(|| dilate(&coverage, width as usize, height as usize, radius));
            let mut icons = Vec::new();
            for slot in &run.inline_icons {
                let (mut x, mut y) = (0., 0.);
                let mut hit = DWRITE_HIT_TEST_METRICS::default();
                layout.HitTestTextPosition(slot.utf16_index, false, &mut x, &mut y, &mut hit)?;
                icons.push((slot.clone(), [x, y + hit.height - slot.size[1]]));
            }
            Ok(GlyphAtlas {
                id: NEXT_ATLAS_ID.fetch_add(1, Ordering::Relaxed),
                size: [width, height],
                rgba: (!run.color_spans.is_empty()).then(|| {
                    bgra.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| {
                            let straight = |c: u8| {
                                ((u32::from(c) * 255) / u32::from(p[3].max(1))).min(255) as u8
                            };
                            [straight(p[2]), straight(p[1]), straight(p[0]), p[3]]
                        })
                        .collect()
                }),
                coverage,
                stroke,
                offset: [-x, -y],
                icons,
            })
        }
    }
}
impl Drop for TextEngine {
    fn drop(&mut self) {
        self.fallback = None;
        self.fonts.clear();
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.loader);
        }
    }
}
fn dilate(mask: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    // Only the 1px and 2px outline styles reach here. Compute the radial weights once.
    let kernel: [[u8; 3]; 3] = std::array::from_fn(|dy| {
        std::array::from_fn(|dx| {
            let distance = (dx as f32).hypot(dy as f32);
            ((r as f32 + 1. - distance).clamp(0., 1.) * 255.).round() as u8
        })
    });
    let mut stroke = vec![0; w * h];
    for y in 0..h {
        for x in 0..w {
            let value = mask[y * w + x];
            if value == 0 {
                continue;
            }
            for j in y.saturating_sub(r)..=(y + r).min(h - 1) {
                for i in x.saturating_sub(r)..=(x + r).min(w - 1) {
                    let weight = kernel[j.abs_diff(y)][i.abs_diff(x)];
                    let alpha = (u16::from(value) * u16::from(weight) + 127) / 255;
                    stroke[j * w + i] = stroke[j * w + i].max(alpha as u8);
                }
            }
        }
    }
    // Ink is drawn over this mask. Keep their combined coverage equal to the dilation.
    for (outer, &ink) in stroke.iter_mut().zip(mask) {
        let remaining = u16::from(255 - ink);
        let ring = u16::from(*outer - ink) * 255 + remaining / 2;
        *outer = ring.checked_div(remaining).unwrap_or(0) as u8;
    }
    stroke
}

/// Single-threaded DirectWrite layout using the same in-memory font collections as rendering.
pub struct DirectWriteTextMeasurer {
    engine: TextEngine,
}

impl DirectWriteTextMeasurer {
    pub fn new() -> Result<Self> {
        Ok(Self {
            engine: TextEngine::new()?,
        })
    }

    pub fn load_font_bytes(&mut self, key: &str, bytes: &[u8]) -> Result<()> {
        self.engine.load_font(key, bytes)
    }

    pub fn set_fallback_font(&mut self, bytes: &[u8]) -> Result<()> {
        self.engine.set_fallback_font(bytes)
    }

    pub fn has_font(&self, key: &str) -> bool {
        self.engine.fonts.contains_key(key)
    }
}

impl DirectWriteTextMeasurer {
    fn request_run(key: &TextCacheKey<'_>) -> TextDrawRun {
        TextDrawRun {
            color_spans: vec![],
            before_run: 0,
            text: key.text.to_string(),
            font_key: key.font_key.to_string(),
            size: f32::from_bits(key.style.size_bits),
            origin: [0.; 2],
            wrap_width: f32::from_bits(key.style.wrap_bits),
            word_wrap: key.style.word_wrap,
            max_lines: key.style.max_lines,
            truncate_ellipsis: key.style.truncate_ellipsis,
            justify_h: key.style.justify_h,
            line_spacing: f32::from_bits(key.style.spacing_bits),
            color: [1.; 4],
            shadow_offset: [0.; 2],
            shadow_color: [0.; 4],
            outline: FontOutline::None,
            monochrome: false,
            inline_icons: key
                .style
                .icons
                .iter()
                .map(|i| InlineIcon {
                    utf16_index: i.utf16_index,
                    size: i.size.map(f32::from_bits),
                    uv_rect: i.uv_rect.map(f32::from_bits),
                    texture_srv_id: i.texture,
                })
                .collect(),
            scissor_rect: [0; 4],
        }
    }
}
impl lychee_emulate::TextMeasurer for DirectWriteTextMeasurer {
    fn caret(
        &self,
        req: &lychee_emulate::TextMeasureRequest<'_>,
        byte: usize,
    ) -> lychee_emulate::UiRect {
        let run = Self::request_run(&TextCacheKey::from_request(req));
        if let Ok((layout, _)) = self.engine.layout(&run) {
            let (mut x, mut y) = (0., 0.);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            let prefix = req.text.get(..byte).unwrap_or(req.text);
            let index = prefix.encode_utf16().count() as u32;
            if unsafe { layout.HitTestTextPosition(index, false, &mut x, &mut y, &mut hit) }.is_ok()
            {
                return lychee_emulate::UiRect::new(x, y, 1., hit.height.max(1.));
            }
        }
        lychee_emulate::FallbackTextMeasurer.caret(req, byte)
    }
    fn measure(&self, req: &lychee_emulate::TextMeasureRequest<'_>) -> lychee_emulate::TextMetrics {
        let key = TextCacheKey::from_request(req);
        let metrics = self.engine.metrics_cache.borrow_mut().resolve(key, |key| {
            Ok(self.engine.layout(&Self::request_run(key))?.1)
        });
        metrics.map_or_else(
            |_| lychee_emulate::FallbackTextMeasurer.measure(req),
            |m| lychee_emulate::TextMetrics {
                width: m.advance,
                height: m.height,
                line_count: m.lines,
                baseline: m.baseline,
            },
        )
    }
}

#[cfg(test)]
mod measurer_tests {
    use super::*;
    use lychee_emulate::{TextMeasureRequest, TextMeasurer};

    #[test]
    fn cache_evicts_one_run_and_keeps_icon_variants_distinct() {
        let mut cache = RunCache::default();
        let req = TextMeasureRequest {
            text: "label",
            font_key: "ui",
            font_height: 12.,
            justify_h: TextJustify::Left,
            line_spacing: 0.,
            max_width: None,
            word_wrap: false,
            inline_icons: &[],
        };
        let mut run = DirectWriteTextMeasurer::request_run(&TextCacheKey::from_request(&req));
        run.inline_icons.push(InlineIcon {
            utf16_index: 0,
            size: [12.; 2],
            uv_rect: [0., 0., 1., 1.],
            texture_srv_id: 0,
        });
        for id in 0..=RUN_CACHE_LIMIT as u32 {
            run.inline_icons[0].texture_srv_id = id;
            assert_eq!(
                cache
                    .resolve(TextCacheKey::from_run(&run), |_| Ok(id))
                    .unwrap(),
                id
            );
        }
        run.inline_icons[0].texture_srv_id = 1;
        assert_eq!(
            cache
                .resolve(TextCacheKey::from_run(&run), |_| panic!(
                    "evicted second entry"
                ))
                .unwrap(),
            1
        );
        run.inline_icons[0].texture_srv_id = 0;
        assert_eq!(
            cache
                .resolve(TextCacheKey::from_run(&run), |_| Ok(99))
                .unwrap(),
            99
        );
    }

    #[test]
    fn directwrite_shapes_latin_and_wraps_cjk() {
        let mut measurer = DirectWriteTextMeasurer::new().unwrap();
        let font =
            std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts/segoeui.ttf");
        measurer
            .load_font_bytes("ui", &std::fs::read(font).unwrap())
            .unwrap();
        let req = TextMeasureRequest {
            text: "WWW",
            font_key: "ui",
            font_height: 20.,
            justify_h: TextJustify::Left,
            line_spacing: 0.,
            max_width: None,
            word_wrap: false,
            inline_icons: &[],
        };
        let latin = measurer.measure(&req);
        assert!(
            latin.width
                > measurer
                    .measure(&TextMeasureRequest {
                        text: "iii",
                        ..req.clone()
                    })
                    .width
                    * 2.
        );
        let cjk = measurer.measure(&TextMeasureRequest {
            text: "中文漢字",
            word_wrap: true,
            max_width: Some(24.),
            ..req
        });
        assert!(cjk.width > 0. && cjk.line_count > 1 && cjk.height > latin.height);
        assert!(latin.baseline > 0. && latin.baseline < latin.height);
    }

    #[test]
    fn directwrite_measures_inline_icon_slot_width() {
        let mut measurer = DirectWriteTextMeasurer::new().unwrap();
        let font =
            std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts/segoeui.ttf");
        measurer
            .load_font_bytes("ui", &std::fs::read(font).unwrap())
            .unwrap();
        let base = TextMeasureRequest {
            text: "AB",
            font_key: "ui",
            font_height: 16.,
            justify_h: TextJustify::Left,
            line_spacing: 0.,
            max_width: None,
            word_wrap: false,
            inline_icons: &[],
        };
        let plain = measurer.measure(&base);
        let icons = [lychee_emulate::TextMeasureIcon {
            utf16_index: 1,
            width: 24.,
            height: 16.,
        }];
        let with_icon = measurer.measure(&TextMeasureRequest {
            text: "A\u{fffc}B",
            inline_icons: &icons,
            ..base
        });
        let delta = with_icon.width - plain.width;
        assert!(
            (delta - 24.).abs() < 2.0,
            "expected ~24px inline icon advance, got delta={delta} (plain={}, with_icon={})",
            plain.width,
            with_icon.width
        );
    }
}
