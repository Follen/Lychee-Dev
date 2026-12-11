//! Pre-layout inherited widget properties (Stage 1 of the UI pipeline).
//!
//! Computes pure hierarchy-inherited properties (`displayed`, `effective_alpha`,
//! `effective_scale`, and designated-scroll-child `scroll_offset`) in a single
//! top-down pass, keeping visibility strictly decoupled from `effective_alpha`
//! and geometry-dependent clipping strictly in Stage 3 (post-layout).

use crate::UiRect;
use crate::fx_hash::FxHashMap;

/// Stage 3 post-layout clip state for a widget (explicitly distinguishes an
/// empty clipped intersection from "unclipped").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipState {
    Visible(UiRect),
    FullyClipped,
}

impl ClipState {
    #[inline]
    pub fn visible_rect(self) -> Option<UiRect> {
        match self {
            Self::Visible(rect) => Some(rect),
            Self::FullyClipped => None,
        }
    }
}

/// Resolved pre-layout properties for a single widget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreLayoutProperties {
    /// True iff this widget and every ancestor satisfy `is_displayed()`.
    pub displayed: bool,
    /// Inherited alpha (`alpha` if `ignore_parent_alpha`, else `parent.effective_alpha * alpha`).
    /// Never forced to `0.0` by hidden visibility so `Show()` cannot leave a frame stuck at `0.0`.
    pub effective_alpha: f32,
    /// Inherited scale (`scale` if `ignore_parent_scale`, else `parent.effective_scale * scale`).
    pub effective_scale: f32,
    /// Cumulative scroll offset in screen pixels across designated `ScrollFrame -> scroll_child_id` edges.
    pub scroll_offset: (f32, f32),
}

impl PreLayoutProperties {
    pub const ROOT: Self = Self {
        displayed: true,
        effective_alpha: 1.0,
        effective_scale: 1.0,
        scroll_offset: (0.0, 0.0),
    };

    pub const MISSING: Self = Self {
        displayed: false,
        effective_alpha: 1.0,
        effective_scale: 1.0,
        scroll_offset: (0.0, 0.0),
    };

    #[inline]
    pub fn visual_changed(self, other: Self) -> bool {
        self.displayed != other.displayed
            || (self.effective_alpha - other.effective_alpha).abs() > f32::EPSILON
            || (self.effective_scale - other.effective_scale).abs() > f32::EPSILON
            || (self.scroll_offset.0 - other.scroll_offset.0).abs() > f32::EPSILON
            || (self.scroll_offset.1 - other.scroll_offset.1).abs() > f32::EPSILON
    }

    #[inline]
    pub fn transform_changed(self, other: Self) -> bool {
        (self.effective_scale - other.effective_scale).abs() > f32::EPSILON
            || (self.scroll_offset.0 - other.scroll_offset.0).abs() > f32::EPSILON
            || (self.scroll_offset.1 - other.scroll_offset.1).abs() > f32::EPSILON
    }
}

impl Default for PreLayoutProperties {
    fn default() -> Self {
        Self::ROOT
    }
}

/// Dense slot-indexed store of [`PreLayoutProperties`] synchronized with `WidgetArena`.
#[derive(Debug, Default)]
pub struct PropertyTree {
    epoch: u64,
    dense: Vec<Option<PreLayoutProperties>>,
    overflow: FxHashMap<u64, PreLayoutProperties>,
}

impl PropertyTree {
    const MAX_DENSE_SLOT: u64 = 1 << 20;

    #[inline]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    #[inline]
    pub fn bump_epoch(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    #[inline]
    pub fn get(&self, id: u64) -> Option<PreLayoutProperties> {
        if id < self.dense.len() as u64 {
            self.dense[id as usize]
        } else {
            self.overflow.get(&id).copied()
        }
    }

    #[inline]
    pub fn set(&mut self, id: u64, props: PreLayoutProperties) -> Option<PreLayoutProperties> {
        if id < Self::MAX_DENSE_SLOT {
            let idx = id as usize;
            if idx >= self.dense.len() {
                self.dense.resize(idx + 1, None);
            }
            std::mem::replace(&mut self.dense[idx], Some(props))
        } else {
            self.overflow.insert(id, props)
        }
    }

    #[inline]
    pub fn remove(&mut self, id: u64) {
        if id < self.dense.len() as u64 {
            self.dense[id as usize] = None;
        } else {
            self.overflow.remove(&id);
        }
    }
}
