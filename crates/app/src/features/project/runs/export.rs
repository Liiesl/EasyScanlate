//! ExportRun: the owned raster-export entity (issue #153,
//! plan sections 4.2 and 6.1).
//!
//! One export at a time per run entity. A dispatch snapshots
//! everything the background work needs into owned data (the
//! project snapshot, per-page base pixels with inpaint patches
//! from the PageCache, and the resolved output paths), mints a
//! run id, and spawns a producer thread feeding per-page
//! results over the thread-to-async bridge (#148) into a
//! foreground consumer. Progress is reported per page
//! (counters, status, and a semantic event per page); dropping
//! the task handle or calling cancel stops the producer at the
//! next page boundary. A page result carrying a run id that is
//! no longer current (cancelled or superseded) is rejected
//! instead of overwriting newer state — the same staleness
//! contract as TranslateRun (#133).
//!
//! Cancel safety beats the legacy behaviour here: the legacy
//! exporter encoded straight to the final path, so a cancel
//! mid-write left a corrupt file. This port encodes each page
//! to a sibling temp file and renames it onto the final path
//! only when the page is complete and the run was not
//! cancelled in between, so a cancelled page never leaves a
//! partial final file (completed pages stay, as in legacy).
//!
//! Rasterizer: ported from the legacy src/app/export.rs
//! tiny-skia rasteriser (premultiply round-trip, inpaint
//! compositing, the global-offset entry mapping, output-path
//! resolution, and per-format encoders keep the legacy
//! semantics), fed from PageCache image data instead of Iced
//! image handles. Text is laid out and rasterized with
//! cosmic-text glyph texels mapped through the entry quad
//! affine; no Iced types cross into this file. Known
//! deviations from the legacy Iced-backend draw, documented
//! rather than hidden: strongly non-affine (warp) quads use
//! the three-corner affine instead of per-glyph perspective,
//! circular textAlign entries lay out as centered straight
//! text instead of ellipse chords, shadow feathering is a
//! single hard offset pass, stroke is an 8-tap halo instead
//! of a true outline stroke, and entry background radius is
//! not rounded. Pipeline orchestration that consumes this
//! entity is issue #154.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cosmic_text::{
    Attrs, Buffer, Color as CosmicColor, Family, FontSystem, Metrics, Shaping, Style, SwashCache,
    Weight, Wrap,
};
use easyscanlate_model::{
    EntryId, EntryStyle, ImageId, ImageMeta, Project, Quad, TextAlign, apply_caps,
};
use gpui_kit::{Context, EventEmitter, RenderImage, Task};
use image::RgbaImage;
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point as SkPoint, PremultipliedColorU8,
    Shader, SpreadMode, Transform as SkTransform,
};

use super::super::page_cache::{PageCache, decode_full};
use crate::services::bridge::spawn_thread_cancellable;

// ---------------------------------------------------------------------
// Snapshot types (owned, Send: they cross into the producer thread)
// ---------------------------------------------------------------------

/// One visible entry as the export rasterizer needs it: stable
/// identity, owning image, the model view quad, display text
/// (selected profile already resolved), and the per-entry
/// style. Built from the project at dispatch time (ADR-0001
/// D7 snapshot rule: the background work never reads the live
/// model).
#[derive(Clone)]
pub(crate) struct ExportEntrySnapshot {
    pub(crate) id: EntryId,
    pub(crate) image_id: ImageId,
    pub(crate) quad: Quad,
    pub(crate) text: String,
    pub(crate) style: EntryStyle,
}

/// Project-level snapshot for one export: page order, global
/// vertical offsets (the stitched-canvas mapping the legacy
/// exporter used so entries spanning a seam still rasterize
/// on both neighbouring pages), owner widths, and every
/// visible entry. Ported from the legacy ExportSnapshot.
#[derive(Clone)]
pub(crate) struct ExportSnapshot {
    global_offsets: Vec<f32>,
    owner_to_idx: HashMap<ImageId, usize>,
    owner_widths: Vec<f32>,
    page_ids: Vec<ImageId>,
    entries: Vec<ExportEntrySnapshot>,
}

impl ExportSnapshot {
    /// Build from the project (legacy build, unchanged:
    /// visible entries with view quad, display text, and
    /// entry style resolved here on the foreground).
    pub(crate) fn build(project: &Project) -> Self {
        let images = project.images();
        let mut global_offsets = Vec::with_capacity(images.len());
        let mut cur = 0.0f32;
        for m in images {
            global_offsets.push(cur);
            cur += m.height;
        }
        let mut owner_to_idx = HashMap::with_capacity(images.len() * 2);
        let mut owner_widths = Vec::with_capacity(images.len());
        let mut page_ids = Vec::with_capacity(images.len());
        for (i, m) in images.iter().enumerate() {
            owner_to_idx.insert(m.id, i);
            owner_widths.push(m.width);
            page_ids.push(m.id);
        }
        let mut entries = Vec::new();
        for e in project.visible_entries() {
            entries.push(ExportEntrySnapshot {
                id: e.id,
                image_id: e.image_id,
                quad: project.view_quad(e),
                text: project.display_text(e).to_string(),
                style: project.entry_style(e.id),
            });
        }
        Self {
            global_offsets,
            owner_to_idx,
            owner_widths,
            page_ids,
            entries,
        }
    }

    /// Entries intersecting one page, mapped into page-local
    /// pixels. Legacy mapping, unchanged: an entry whose
    /// global bounds intersect the page global interval is
    /// drawn on that page translated by the offset delta, so
    /// entries spanning a seam or hanging past their owner
    /// appear on both pages. X is scaled when the target
    /// page pixel width differs from the owner model width
    /// (capped decode tier), exactly as legacy.
    fn entries_for_page(
        &self,
        image_id: ImageId,
        page_w: u32,
        page_h: u32,
    ) -> Vec<ExportEntrySnapshot> {
        let w = page_w as f32;
        if w <= 0.0 || page_h == 0 {
            return Vec::new();
        }
        let page_idx = self.page_ids.iter().position(|id| *id == image_id);
        let Some(page_idx) = page_idx else {
            return Vec::new();
        };
        let page_g0 = self.global_offsets.get(page_idx).copied().unwrap_or(0.0);
        let page_g1 = page_g0 + page_h as f32;
        let mut out = Vec::new();
        for e in &self.entries {
            let [vx0, vy0, vx1, vy1] = e.quad.bounds();
            let Some(&owner_idx) = self.owner_to_idx.get(&e.image_id) else {
                continue;
            };
            let owner_g0 = self.global_offsets.get(owner_idx).copied().unwrap_or(0.0);
            let owner_w = self.owner_widths.get(owner_idx).copied().unwrap_or(w);
            let scale_x = if owner_w > 1.0 && (owner_w - w).abs() > 0.5 {
                w / owner_w
            } else {
                1.0
            };
            let gx0 = vx0 * scale_x;
            let gx1 = vx1 * scale_x;
            let gy0 = owner_g0 + vy0;
            let gy1 = owner_g0 + vy1;
            if gx1 <= 0.0 || gx0 >= w || gy1 <= page_g0 || gy0 >= page_g1 {
                continue;
            }
            let dy = owner_g0 - page_g0;
            let mut q = e.quad;
            for p in &mut q.points {
                p[0] *= scale_x;
                p[1] += dy;
            }
            out.push(ExportEntrySnapshot {
                id: e.id,
                image_id: e.image_id,
                quad: q,
                text: e.text.clone(),
                style: e.style.clone(),
            });
        }
        out
    }
}

/// One page of work: identity, output destination, base
/// pixels, and inpaint patches, all snapshotted at dispatch.
/// A base decode failure is carried as base_error so the page
/// fails per-page at export time (legacy parity: one bad
/// source never aborts the whole export).
#[derive(Clone)]
pub(crate) struct ExportPageJob {
    pub(crate) idx: usize,
    pub(crate) image_id: ImageId,
    pub(crate) out_path: PathBuf,
    pub(crate) ext: String,
    pub(crate) base: RgbaImage,
    pub(crate) base_error: Option<String>,
    pub(crate) inpaint: Vec<([f32; 4], RgbaImage)>,
}

/// A whole export dispatch: destination folder, every page
/// job in model order, and the project snapshot the
/// rasterizer maps entries through.
#[derive(Clone)]
pub(crate) struct ExportPlan {
    pub(crate) folder: PathBuf,
    pub(crate) pages: Vec<ExportPageJob>,
    pub(crate) snapshot: ExportSnapshot,
}

impl ExportPlan {
    /// Number of pages in this export.
    pub(crate) fn total(&self) -> usize {
        self.pages.len()
    }
}

/// One streamed page result from the producer thread.
#[derive(Debug, Clone)]
pub(crate) struct ExportPageResult {
    pub(crate) run_id: u64,
    pub(crate) idx: usize,
    pub(crate) image_id: ImageId,
    pub(crate) result: Result<PathBuf, String>,
}

// ---------------------------------------------------------------------
// Plan building (foreground seam consumed by editor/pipeline)
// ---------------------------------------------------------------------

/// Resolve one output path (legacy resolve_out_path,
/// unchanged): the source extension lowercased (png when
/// absent), the mmtl extraction id prefix stripped from the
/// stem, a "_export" suffix, and " (n)" dedup against both
/// the filesystem and this batch's reservations.
pub(crate) fn resolve_out_path(
    folder: &Path,
    src_path: &str,
    image_id: ImageId,
    reserved: &HashSet<PathBuf>,
) -> (PathBuf, String) {
    let src = Path::new(src_path);
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let raw_stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let id_prefix = format!("{}_", image_id.0);
    let stem = if let Some(stripped) = raw_stem.strip_prefix(id_prefix.as_str()) {
        if stripped.is_empty() {
            raw_stem
        } else {
            stripped
        }
    } else {
        raw_stem
    };
    let mut out_name = format!("{stem}_export.{ext}");
    let mut out_path = folder.join(&out_name);
    if out_path.exists() || reserved.contains(&out_path) {
        let mut n = 1;
        loop {
            out_name = format!("{stem}_export ({n}).{ext}");
            out_path = folder.join(&out_name);
            if !out_path.exists() && !reserved.contains(&out_path) {
                break;
            }
            n += 1;
            if n > 999 {
                break;
            }
        }
    }
    (out_path, ext)
}

/// Pixels out of a retained RenderImage tier (PageCache data
/// in place of the legacy Iced handle conversion): frame 0
/// bytes plus its declared size, validated.
fn render_image_to_rgba(image: &RenderImage) -> Option<RgbaImage> {
    let size = image.size(0);
    let w = size.width.0;
    let h = size.height.0;
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    let bytes = image.as_bytes(0)?;
    if bytes.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    RgbaImage::from_raw(w, h, crate::bgra::bgra_to_rgba(bytes))
}

/// Base pixels for one page: the PageCache best tier when
/// decoded, otherwise a fresh decode of the entry source
/// path through the same pure page-decode the cache uses.
/// Failures degrade to a per-page error (1x1 placeholder,
/// never rasterized because base_error short-circuits).
fn base_pixels_for(meta: &ImageMeta, cache: &PageCache) -> (RgbaImage, Option<String>) {
    let decoded = cache
        .get(meta.id)
        .and_then(|entry| entry.image().and_then(|img| render_image_to_rgba(img)));
    if let Some(rgba) = decoded {
        return (rgba, None);
    }
    let path = cache
        .get(meta.id)
        .map(|entry| entry.path().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(&meta.path));
    match decode_full(&path) {
        Some(page) => {
            let (w, h) = (page.width(), page.height());
            match RgbaImage::from_raw(w, h, page.into_rgba()) {
                Some(rgba) => (rgba, None),
                None => (
                    RgbaImage::new(1, 1),
                    Some(format!("{}: open failed: invalid decoded page", meta.path)),
                ),
            }
        }
        // Legacy open-failure wording; per-page, never fatal.
        // (page_cache::decode_full is Option: its None folds
        // decode_page's Err away, so the message stays generic.)
        None => (
            RgbaImage::new(1, 1),
            Some(format!(
                "{}: open failed: could not decode image",
                meta.path
            )),
        ),
    }
}

/// Build a dispatch plan from the project plus the page
/// cache, creating the destination folder first (legacy
/// handle_export_picked folder semantics). Base pixels and
/// inpaint patches are snapshotted here on the foreground;
/// the producer thread only rasterizes and encodes.
pub(crate) fn build_export_plan(
    project: &Project,
    cache: &PageCache,
    folder: &Path,
) -> Result<ExportPlan, String> {
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("cannot create folder {}: {e}", folder.display()))?;
    let snapshot = ExportSnapshot::build(project);
    let mut reserved: HashSet<PathBuf> = HashSet::new();
    let mut pages = Vec::with_capacity(project.images().len());
    for (idx, meta) in project.images().iter().enumerate() {
        let (out_path, ext) = resolve_out_path(folder, &meta.path, meta.id, &reserved);
        reserved.insert(out_path.clone());
        let (base, base_error) = base_pixels_for(meta, cache);
        let inpaint = cache
            .get(meta.id)
            .map(|entry| {
                entry
                    .inpaint_layers()
                    .iter()
                    .filter_map(|layer| {
                        render_image_to_rgba(layer.image()).map(|rgba| (layer.bounds(), rgba))
                    })
                    .collect()
            })
            .unwrap_or_default();
        pages.push(ExportPageJob {
            idx,
            image_id: meta.id,
            out_path,
            ext,
            base,
            base_error,
            inpaint,
        });
    }
    Ok(ExportPlan {
        folder: folder.to_path_buf(),
        pages,
        snapshot,
    })
}

// ---------------------------------------------------------------------
// Rasterizer (tiny-skia; legacy premultiply helpers, sequential)
// ---------------------------------------------------------------------

/// Stateful rasterizer for one producer thread: owns the
/// cosmic FontSystem (system fonts load once per export) and
/// its swash glyph cache.
pub(crate) struct ExportRasterizer {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl ExportRasterizer {
    pub(crate) fn new() -> Self {
        // Own cosmic database on the producer thread: system fonts plus the
        // same bundled bytes GPUI registered (issue #256), so export shapes
        // Anime Ace and falls back for Hangul exactly like the viewer.
        let mut font_system = FontSystem::new();
        for bytes in crate::fonts::BUNDLED_FONT_FACES {
            font_system.db_mut().load_font_data(bytes.to_vec());
        }
        Self {
            font_system,
            swash_cache: SwashCache::new(),
        }
    }

    /// Rasterize one page: composite inpaint patches onto the
    /// base (legacy imageops overlay at rounded bounds), then
    /// draw every mapped entry background and text onto a
    /// tiny-skia pixmap and demultiply back to straight RGBA.
    pub(crate) fn rasterize_page(
        &mut self,
        base: RgbaImage,
        inpaint: &[([f32; 4], RgbaImage)],
        snapshot: &ExportSnapshot,
        image_id: ImageId,
    ) -> RgbaImage {
        let mut out = base;
        for (bounds, patch) in inpaint {
            let x = bounds[0].round() as i64;
            let y = bounds[1].round() as i64;
            image::imageops::overlay(&mut out, patch, x, y);
        }
        let (w, h) = out.dimensions();
        if w == 0 || h == 0 {
            return out;
        }
        let mut pix = rgba_to_pixmap(&out);
        let entries = snapshot.entries_for_page(image_id, w, h);
        for entry in &entries {
            draw_entry_background(&mut pix, &entry.quad, &entry.style);
            self.draw_entry_text(&mut pix, &entry.quad, &entry.style, &entry.text);
        }
        pixmap_to_rgba(pix)
    }

    /// Draw one entry's text as cosmic glyph texels mapped
    /// through the quad affine: shadow pass, stroke halo,
    /// then fill (solid, or per-texel gradient sampling).
    /// Vertical placement centers the fitted block in the
    /// box (legacy y_offset); horizontal follows text_align
    /// (Circular lays out centered-straight, documented
    /// deviation).
    fn draw_entry_text(&mut self, pix: &mut Pixmap, quad: &Quad, style: &EntryStyle, text: &str) {
        let display = apply_caps(text, style.caps);
        if display.trim().is_empty() {
            return;
        }
        let bounds = quad.bounds();
        let bw = bounds[2] - bounds[0];
        let bh = bounds[3] - bounds[1];
        if !bw.is_finite() || !bh.is_finite() || bw < 1.0 || bh < 1.0 {
            return;
        }
        let Some(affine) = ExportAffine::from_quad(*quad, bw, bh) else {
            return;
        };
        let font_size = fit_font_size(&mut self.font_system, &display, style, bw, bh);
        let lh = style.line_height.clamp(0.5, 3.0);
        let buffer = shape_buffer(&mut self.font_system, &display, style, font_size, bw);
        let run_count = buffer.layout_runs().count();
        if run_count == 0 {
            return;
        }
        let total_height = run_count as f32 * font_size * lh;
        let y0 = ((bh - total_height).max(0.0)) / 2.0;
        let mut texels: Vec<(f32, f32, u8)> = Vec::new();
        for run in buffer.layout_runs() {
            let x_off = match style.text_align {
                TextAlign::Left => 0.0,
                TextAlign::Center | TextAlign::Circular => (bw - run.line_w).max(0.0) / 2.0,
                TextAlign::Right => (bw - run.line_w).max(0.0),
            };
            for glyph in run.glyphs {
                let phys = glyph.physical((0.0, 0.0), 1.0);
                let line_y = run.line_y;
                self.swash_cache.with_pixels(
                    &mut self.font_system,
                    phys.cache_key,
                    CosmicColor::rgb(255, 255, 255),
                    |x, y, color| {
                        texels.push((
                            x_off + phys.x as f32 + x as f32 + 0.5,
                            y0 + line_y + phys.y as f32 + y as f32 + 0.5,
                            color.a(),
                        ));
                    },
                );
            }
        }
        if texels.is_empty() {
            return;
        }
        if style.shadow_enabled {
            let rad = (style.shadow_angle - 90.0).to_radians();
            let dx = rad.cos() * style.shadow_distance;
            let dy = rad.sin() * style.shadow_distance;
            let color = style.shadow_color;
            splat_texels(pix, &texels, &affine, dx, dy, |_, _| color);
        }
        if style.stroke_width > 0.0 {
            let d = style.stroke_width;
            const DIRS: [(f32, f32); 8] = [
                (1.0, 0.0),
                (-1.0, 0.0),
                (0.0, 1.0),
                (0.0, -1.0),
                (0.7071, 0.7071),
                (0.7071, -0.7071),
                (-0.7071, 0.7071),
                (-0.7071, -0.7071),
            ];
            for (ox, oy) in DIRS {
                splat_texels(pix, &texels, &affine, ox * d, oy * d, |x, y| {
                    stroke_color_at(style, bw, bh, x, y)
                });
            }
        }
        splat_texels(pix, &texels, &affine, 0.0, 0.0, |x, y| {
            fill_color_at(style, bw, bh, x, y)
        });
    }
}

impl Default for ExportRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

/// Affine map from entry box space (0..bw, 0..bh) into page
/// pixels, solved from the ordered quad corners TL/TR/BL.
#[derive(Clone, Copy)]
struct ExportAffine {
    origin: [f32; 2],
    ux: [f32; 2],
    uy: [f32; 2],
    scale: f32,
}

impl ExportAffine {
    fn from_quad(quad: Quad, bw: f32, bh: f32) -> Option<Self> {
        if bw <= 0.0 || bh <= 0.0 || !bw.is_finite() || !bh.is_finite() {
            return None;
        }
        let o = quad.ordered();
        let ux = [(o[1][0] - o[0][0]) / bw, (o[1][1] - o[0][1]) / bw];
        let uy = [(o[3][0] - o[0][0]) / bh, (o[3][1] - o[0][1]) / bh];
        if ux.iter().chain(uy.iter()).any(|v| !v.is_finite()) {
            return None;
        }
        let lx = (ux[0] * ux[0] + ux[1] * ux[1]).sqrt();
        let ly = (uy[0] * uy[0] + uy[1] * uy[1]).sqrt();
        Some(Self {
            origin: o[0],
            ux,
            uy,
            scale: ((lx + ly) / 2.0).max(0.05),
        })
    }

    fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.origin[0] + self.ux[0] * p[0] + self.uy[0] * p[1],
            self.origin[1] + self.ux[1] * p[0] + self.uy[1] * p[1],
        ]
    }
}

/// Shape text into a cosmic buffer wrapped at wrap_w, with
/// the entry typography (family, weight, style, letter
/// spacing in EM exactly as legacy converted it).
fn shape_buffer(
    font_system: &mut FontSystem,
    text: &str,
    style: &EntryStyle,
    font_size: f32,
    wrap_w: f32,
) -> Buffer {
    let lh = style.line_height.clamp(0.5, 3.0);
    let ls = style.letter_spacing.clamp(0.0, 20.0);
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, font_size * lh));
    buffer.set_size(font_system, Some(wrap_w.max(1.0)), None);
    buffer.set_wrap(font_system, Wrap::WordOrGlyph);
    let mut attrs = Attrs::new();
    // Same family resolution as the viewer (`entry_font_family`): a legacy
    // style without a family is not left to cosmic's sans-serif default.
    attrs = attrs.family(Family::Name(crate::fonts::entry_font_family(style)));
    if style.bold {
        attrs = attrs.weight(Weight::BOLD);
    }
    if style.italic {
        attrs = attrs.style(Style::Italic);
    }
    if ls > 0.0 && font_size > 0.0 {
        attrs = attrs.letter_spacing(ls / font_size);
    }
    buffer.set_text(font_system, text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    buffer
}

/// Wrapped height of text at one size (runs x line height).
fn measured_height(
    font_system: &mut FontSystem,
    text: &str,
    style: &EntryStyle,
    font_size: f32,
    wrap_w: f32,
) -> f32 {
    let buffer = shape_buffer(font_system, text, style, font_size, wrap_w);
    let lh = style.line_height.clamp(0.5, 3.0);
    buffer.layout_runs().count() as f32 * font_size * lh
}

/// Fitted font size: the legacy fit_font_metrics contract
/// (largest size whose wrapped height fits the box), done as
/// a bounded binary search over cosmic measurement.
fn fit_font_size(
    font_system: &mut FontSystem,
    text: &str,
    style: &EntryStyle,
    bw: f32,
    bh: f32,
) -> f32 {
    if !style.auto_size {
        return style.font_size.max(1.0);
    }
    if measured_height(font_system, text, style, 1.0, bw) > bh {
        return 1.0;
    }
    let mut lo = 1.0f32;
    let mut hi = bh.max(1.0);
    for _ in 0..18 {
        let mid = (lo + hi) / 2.0;
        if measured_height(font_system, text, style, mid, bw) <= bh {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo.max(1.0)
}

/// Gradient parameter t along the unified angle convention
/// (0 = bottom-to-top, 90 = left-to-right, 180 = top-to-bottom):
/// flow vector (cos(a-90), sin(a-90)), normalized by the box
/// extent along that vector.
fn gradient_t(angle_deg: f32, bw: f32, bh: f32, x: f32, y: f32) -> f32 {
    let rad = (angle_deg - 90.0).to_radians();
    let (dx, dy) = (rad.cos(), rad.sin());
    let extent = dx.abs() * bw + dy.abs() * bh;
    if extent < 1e-6 {
        return 0.5;
    }
    (0.5 + ((x - bw / 2.0) * dx + (y - bh / 2.0) * dy) / extent).clamp(0.0, 1.0)
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    out
}

fn fill_color_at(style: &EntryStyle, bw: f32, bh: f32, x: f32, y: f32) -> [u8; 4] {
    if style.text_gradient {
        lerp_rgba(
            style.gradient_a,
            style.gradient_b,
            gradient_t(style.gradient_angle, bw, bh, x, y),
        )
    } else {
        style.text_color
    }
}

fn stroke_color_at(style: &EntryStyle, bw: f32, bh: f32, x: f32, y: f32) -> [u8; 4] {
    if style.stroke_gradient {
        lerp_rgba(
            style.stroke_gradient_a,
            style.stroke_gradient_b,
            gradient_t(style.stroke_gradient_angle, bw, bh, x, y),
        )
    } else {
        style.stroke_color
    }
}

/// Straight RGBA to a tiny-skia solid color (legacy
/// into_paint conversion; invalid channels fall back to
/// transparent instead of panicking on a producer thread).
fn sk_color(rgba: [u8; 4]) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(
        rgba[0] as f32 / 255.0,
        rgba[1] as f32 / 255.0,
        rgba[2] as f32 / 255.0,
        rgba[3] as f32 / 255.0,
    )
    .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

/// Entry background: fill the mapped quad polygon with the
/// solid bg color or a two-stop linear gradient along the
/// bg gradient angle (legacy bg_fill_in_rect, in page space).
fn draw_entry_background(pix: &mut Pixmap, quad: &Quad, style: &EntryStyle) {
    if !style.bg_gradient && style.bg_color[3] == 0 {
        return;
    }
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(quad.points[0][0], quad.points[0][1]);
    for p in &quad.points[1..] {
        builder.line_to(p[0], p[1]);
    }
    builder.close();
    let Some(path) = builder.finish() else {
        return;
    };
    let paint = if style.bg_gradient {
        let bounds = quad.bounds();
        let bw = (bounds[2] - bounds[0]).max(0.0);
        let bh = (bounds[3] - bounds[1]).max(0.0);
        let rad = (style.bg_gradient_angle - 90.0).to_radians();
        let (dx, dy) = (rad.cos(), rad.sin());
        let cx = (bounds[0] + bounds[2]) / 2.0;
        let cy = (bounds[1] + bounds[3]) / 2.0;
        let extent = (dx.abs() * bw + dy.abs() * bh) / 2.0;
        let stops = vec![
            GradientStop::new(0.0, sk_color(style.bg_gradient_a)),
            GradientStop::new(1.0, sk_color(style.bg_gradient_b)),
        ];
        match LinearGradient::new(
            SkPoint {
                x: cx - dx * extent,
                y: cy - dy * extent,
            },
            SkPoint {
                x: cx + dx * extent,
                y: cy + dy * extent,
            },
            stops,
            SpreadMode::Pad,
            SkTransform::identity(),
        ) {
            Some(shader) => Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            },
            None => return,
        }
    } else {
        Paint {
            shader: Shader::SolidColor(sk_color(style.bg_color)),
            anti_alias: true,
            ..Default::default()
        }
    };
    pix.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        SkTransform::identity(),
        None,
    );
}

/// Blend one texel block (a destination square of about the
/// affine scale, in page pixels) onto the pixmap with
/// straight-alpha source-over math on premultiplied pixels.
fn blend_block(pix: &mut Pixmap, cx: f32, cy: f32, scale: f32, color: [u8; 4], coverage: u8) {
    let alpha = (color[3] as u32 * coverage as u32 + 127) / 255;
    if alpha == 0 || !cx.is_finite() || !cy.is_finite() {
        return;
    }
    let block = scale.ceil().max(1.0) as i32;
    let x0 = (cx - block as f32 / 2.0).floor() as i32;
    let y0 = (cy - block as f32 / 2.0).floor() as i32;
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let sr = (color[0] as u32 * alpha + 127) / 255;
    let sg = (color[1] as u32 * alpha + 127) / 255;
    let sb = (color[2] as u32 * alpha + 127) / 255;
    let inv = 255 - alpha;
    let pixels = pix.pixels_mut();
    let stride = pw as usize;
    for py in y0..y0 + block {
        if py < 0 || py >= ph {
            continue;
        }
        for px in x0..x0 + block {
            if px < 0 || px >= pw {
                continue;
            }
            let idx = py as usize * stride + px as usize;
            let dst = pixels[idx];
            let r = sr + (dst.red() as u32 * inv + 127) / 255;
            let g = sg + (dst.green() as u32 * inv + 127) / 255;
            let b = sb + (dst.blue() as u32 * inv + 127) / 255;
            let a = alpha + (dst.alpha() as u32 * inv + 127) / 255;
            pixels[idx] = PremultipliedColorU8::from_rgba(
                r.min(255) as u8,
                g.min(255) as u8,
                b.min(255) as u8,
                a.min(255) as u8,
            )
            .unwrap_or(dst);
        }
    }
}

/// Splat texels (box space) through the affine onto the
/// pixmap; color_at resolves the straight RGBA per texel.
fn splat_texels<F: Fn(f32, f32) -> [u8; 4]>(
    pix: &mut Pixmap,
    texels: &[(f32, f32, u8)],
    affine: &ExportAffine,
    dx: f32,
    dy: f32,
    color_at: F,
) {
    for &(x, y, cov) in texels {
        if cov == 0 {
            continue;
        }
        let p = affine.apply([x + dx, y + dy]);
        let color = color_at(x, y);
        blend_block(pix, p[0], p[1], affine.scale, color, cov);
    }
}

/// Straight RGBA to premultiplied pixmap (legacy
/// rgba_to_pixmap math, sequential).
fn rgba_to_pixmap(img: &RgbaImage) -> Pixmap {
    let (w, h) = img.dimensions();
    let mut pix = Pixmap::new(w, h).unwrap_or_else(|| Pixmap::new(1, 1).unwrap());
    let raw = img.as_raw();
    for (i, dst) in pix.pixels_mut().iter_mut().enumerate() {
        let o = i * 4;
        if o + 3 >= raw.len() {
            break;
        }
        *dst = PremultipliedColorU8::from_rgba(raw[o], raw[o + 1], raw[o + 2], raw[o + 3])
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    pix
}

/// Premultiplied pixmap back to straight RGBA (legacy
/// pixmap_to_rgba demultiply math, sequential).
fn pixmap_to_rgba(pix: Pixmap) -> RgbaImage {
    let (w, h) = (pix.width(), pix.height());
    let src = pix.pixels();
    let mut data = vec![0u8; src.len() * 4];
    for (i, px) in src.iter().enumerate() {
        let c = px.demultiply();
        let o = i * 4;
        data[o] = c.red();
        data[o + 1] = c.green();
        data[o + 2] = c.blue();
        data[o + 3] = c.alpha();
    }
    RgbaImage::from_raw(w, h, data).unwrap_or_else(|| RgbaImage::new(w.max(1), h.max(1)))
}

// ---------------------------------------------------------------------
// Encoding (temp file + atomic rename; legacy encoders)
// ---------------------------------------------------------------------

/// Sibling temp path for one page encode: hidden-ish name in
/// the same folder/filesystem so the final rename is atomic.
fn temp_path_for(out_path: &Path, run_id: u64, idx: usize) -> PathBuf {
    let name = out_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".to_string());
    out_path.with_file_name(format!(".{name}.part-{run_id}-{idx}"))
}

/// Encode with the legacy per-extension settings (JPEG q95 to
/// RGB, png/bmp/tiff/webp native, png fallback).
fn encode_rgba_to_path(rgba: &RgbaImage, ext: &str, path: &Path) -> Result<(), String> {
    match ext {
        "jpg" | "jpeg" => {
            let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(file, 95);
            let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
            encoder
                .encode(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| e.to_string())
        }
        "bmp" => rgba
            .save_with_format(path, image::ImageFormat::Bmp)
            .map_err(|e| e.to_string()),
        "tiff" | "tif" => rgba
            .save_with_format(path, image::ImageFormat::Tiff)
            .map_err(|e| e.to_string()),
        "webp" => rgba
            .save_with_format(path, image::ImageFormat::WebP)
            .map_err(|e| e.to_string()),
        _ => rgba
            .save_with_format(path, image::ImageFormat::Png)
            .map_err(|e| e.to_string()),
    }
}

/// Export one page: rasterize, encode to the temp sibling,
/// and rename onto the final path. The cancel flag is
/// checked before rasterizing, before encoding, and again
/// before the rename — a page cancelled at any point removes
/// its temp file and never touches the final path.
pub(crate) fn export_page(
    job: &ExportPageJob,
    snapshot: &ExportSnapshot,
    run_id: u64,
    cancel: &AtomicBool,
    rasterizer: &mut ExportRasterizer,
) -> Result<PathBuf, String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("export cancelled".to_string());
    }
    if let Some(e) = &job.base_error {
        return Err(e.clone());
    }
    let rgba = rasterizer.rasterize_page(job.base.clone(), &job.inpaint, snapshot, job.image_id);
    if cancel.load(Ordering::SeqCst) {
        return Err("export cancelled".to_string());
    }
    let temp = temp_path_for(&job.out_path, run_id, job.idx);
    if let Err(e) = encode_rgba_to_path(&rgba, &job.ext, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{}: {e}", job.out_path.display()));
    }
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&temp);
        return Err("export cancelled".to_string());
    }
    std::fs::rename(&temp, &job.out_path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", job.out_path.display())
    })?;
    Ok(job.out_path.clone())
}

/// Producer core loop (runs on the producer thread in
/// production; driven synchronously in tests): export each
/// page in order, emitting one result per page, stopping at
/// the next page boundary once cancelled or once the
/// consumer goes away (emit returns false).
pub(crate) fn export_pages_streaming<F: FnMut(ExportPageResult) -> bool>(
    pages: Vec<ExportPageJob>,
    snapshot: &ExportSnapshot,
    run_id: u64,
    cancel: &AtomicBool,
    rasterizer: &mut ExportRasterizer,
    mut emit: F,
) {
    for job in &pages {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let result = export_page(job, snapshot, run_id, cancel, rasterizer);
        let item = ExportPageResult {
            run_id,
            idx: job.idx,
            image_id: job.image_id,
            result,
        };
        if !emit(item) {
            break;
        }
    }
}

// ---------------------------------------------------------------------
// Run entity
// ---------------------------------------------------------------------

/// Explicit run state. Counters are the legacy export
/// counters (done counts successes and failures; saved is
/// done minus failed). The previous outcome stays readable
/// after completion or failure; a new dispatch replaces it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ExportRunStatus {
    #[default]
    Idle,
    Running {
        run_id: u64,
        total: usize,
        done: usize,
        failed: usize,
    },
    Completed {
        run_id: u64,
        saved: usize,
        total: usize,
        failed: usize,
    },
    /// message is the full status line (legacy wording:
    /// "Export failed: ..." or "Nothing to export.").
    Failed {
        run_id: u64,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

/// Semantic facts emitted by the run for owners that react
/// beyond redraws (status line, command policy, pipeline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExportRunEvent {
    Started {
        run_id: u64,
        total: usize,
    },
    /// One page landed (progress tick): done includes it.
    PageFinished {
        run_id: u64,
        idx: usize,
        image_id: ImageId,
        out_path: PathBuf,
        done: usize,
        total: usize,
    },
    /// One page failed; siblings continue (legacy envelope).
    PageFailed {
        run_id: u64,
        idx: usize,
        image_id: ImageId,
        message: String,
        done: usize,
        total: usize,
    },
    Finished {
        run_id: u64,
        saved: usize,
        total: usize,
        failed: usize,
    },
    Failed {
        run_id: u64,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

/// Legacy status-line wording for one run state (kept
/// byte-identical so the GPUI status reads like the Iced
/// one; the pipeline progress bar in #154 consumes the
/// counters, this feeds the text status).
pub(crate) fn export_status_line(status: &ExportRunStatus, folder: &Path) -> String {
    match status {
        ExportRunStatus::Idle => String::new(),
        ExportRunStatus::Running {
            total,
            done,
            failed,
            ..
        } => {
            if *failed > 0 {
                format!("Exporting {done} of {total} image(s)... ({failed} failed)")
            } else {
                format!("Exporting {done} of {total} image(s)...")
            }
        }
        ExportRunStatus::Completed { saved, .. } => {
            format!("Saved {saved} image(s) to {}", folder.display())
        }
        ExportRunStatus::Failed { message, .. } => message.clone(),
        ExportRunStatus::Cancelled { .. } => "Export cancelled.".to_string(),
    }
}

/// In-flight manual export reading for the shell progress overlay
/// (SH-02, #324): the legacy `exporting` card's counters and
/// destination folder. Taken only while the run is Running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportOverlayState {
    pub(crate) done: usize,
    pub(crate) total: usize,
    pub(crate) failed: usize,
    /// Destination folder of the current dispatch (legacy
    /// `export_folder`); set by `start` before the status flips to
    /// Running.
    pub(crate) folder: Option<PathBuf>,
}

/// The export-run entity owned by the project editor (or the
/// pipeline in #154). Data-only (no Render): the editor
/// observes it for the command policy and status, reads its
/// counters/errors through accessors, and subscribes to its
/// events. Dropping the entity sets the producer cancel flag
/// (see Drop) so a closed tab never leaves a producer thread
/// rasterizing into a dead consumer.
pub(crate) struct ExportRun {
    run_id: u64,
    status: ExportRunStatus,
    folder: Option<PathBuf>,
    errors: Vec<String>,
    cancel: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl Default for ExportRun {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ExportRun {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

impl ExportRun {
    pub(crate) fn new() -> Self {
        Self {
            run_id: 0,
            status: ExportRunStatus::Idle,
            folder: None,
            errors: Vec::new(),
            cancel: None,
            task: None,
        }
    }

    pub(crate) fn status(&self) -> &ExportRunStatus {
        &self.status
    }

    /// Destination folder of the current/last dispatch.
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Per-page failure messages of the current/last
    /// dispatch, in arrival order (legacy export_errors).
    /// Test-only reader; the status lines use the field.
    #[cfg(test)]
    pub(crate) fn errors(&self) -> &[String] {
        &self.errors
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, ExportRunStatus::Running { .. })
    }

    /// The shell progress overlay's reading of the run (SH-02, #324):
    /// live counters and folder while Running, None otherwise. The
    /// legacy overlay gated on the tab's `exporting` flag, which only
    /// covered the in-flight stream.
    pub(crate) fn overlay_state(&self) -> Option<ExportOverlayState> {
        match self.status {
            ExportRunStatus::Running {
                total,
                done,
                failed,
                ..
            } => Some(ExportOverlayState {
                done,
                total,
                failed,
                folder: self.folder.clone(),
            }),
            _ => None,
        }
    }

    /// Test-only hold (SH-02 overlay test): drop the consumer task
    /// and the producer flag without changing the Running status, so
    /// a test can render and cancel the shell card deterministically
    /// instead of racing the producer's page results. Dropping the
    /// task closes the bridge receiver, which stops the producer at
    /// its next send.
    #[cfg(test)]
    pub(crate) fn hold_for_test(&mut self) {
        self.task = None;
        self.cancel = None;
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    /// Begin an export run over the plan. Returns the new run
    /// id, or None when a run is already in flight (the
    /// caller reports the busy state; this run keeps owning
    /// the work). An empty plan records the legacy "Nothing
    /// to export." failure under a fresh run id and also
    /// returns Some — no producer is spawned either way the
    /// caller can tell busy from dispatched by is_running.
    pub(crate) fn start(&mut self, plan: ExportPlan, cx: &mut Context<Self>) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let run_id = self.mint_run_id();
        let total = plan.pages.len();
        self.folder = Some(plan.folder.clone());
        self.errors.clear();
        if total == 0 {
            let message = "Nothing to export.".to_string();
            self.status = ExportRunStatus::Failed {
                run_id,
                message: message.clone(),
            };
            cx.notify();
            cx.emit(ExportRunEvent::Failed { run_id, message });
            return Some(run_id);
        }
        self.status = ExportRunStatus::Running {
            run_id,
            total,
            done: 0,
            failed: 0,
        };
        cx.notify();
        cx.emit(ExportRunEvent::Started { run_id, total });

        let ExportPlan {
            pages, snapshot, ..
        } = plan;
        let (mut rx, cancel) = spawn_thread_cancellable::<ExportPageResult>(move |tx, flag| {
            let mut rasterizer = ExportRasterizer::new();
            export_pages_streaming(pages, &snapshot, run_id, &flag, &mut rasterizer, |item| {
                tx.send(item).is_ok()
            });
        });
        self.cancel = Some(cancel);
        self.task = Some(cx.spawn(async move |this, cx| {
            while let Some(item) = rx.recv().await {
                let _ = this.update(cx, |run, cx| {
                    run.record_page_result(item, cx);
                });
            }
            let _ = this.update(cx, |run, cx| {
                run.finish_stream(run_id, cx);
            });
        }));
        Some(run_id)
    }

    /// Cancel the in-flight run, if any: set the producer
    /// flag (it stops at the next page boundary and removes
    /// any temp file for the page in flight), drop the
    /// consumer task (the bridge receiver closes, so further
    /// producer sends fail), and clear the pending counters
    /// into the Cancelled state. Late page results are stale
    /// and rejected. A no-op status-wise when not running.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::SeqCst);
        }
        self.task = None;
        self.cancel = None;
        if let ExportRunStatus::Running { run_id, .. } = self.status {
            self.status = ExportRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(ExportRunEvent::Cancelled { run_id });
        }
    }

    /// Apply one streamed page result iff it belongs to the
    /// current Running run. Returns whether it was accepted.
    /// One failure never drops sibling successes (legacy
    /// envelope): the run finalizes when every page landed.
    pub(crate) fn record_page_result(
        &mut self,
        item: ExportPageResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let (total, done, failed) = match self.status {
            ExportRunStatus::Running {
                run_id: current,
                total,
                done,
                failed,
            } if current == item.run_id => (total, done, failed),
            _ => return false,
        };
        let done = done + 1;
        let (failed, event) = match &item.result {
            Ok(path) => (
                failed,
                ExportRunEvent::PageFinished {
                    run_id: item.run_id,
                    idx: item.idx,
                    image_id: item.image_id,
                    out_path: path.clone(),
                    done,
                    total,
                },
            ),
            Err(e) => {
                self.errors.push(e.clone());
                (
                    failed + 1,
                    ExportRunEvent::PageFailed {
                        run_id: item.run_id,
                        idx: item.idx,
                        image_id: item.image_id,
                        message: e.clone(),
                        done,
                        total,
                    },
                )
            }
        };
        self.status = ExportRunStatus::Running {
            run_id: item.run_id,
            total,
            done,
            failed,
        };
        cx.notify();
        cx.emit(event);
        if done >= total {
            self.finalize(item.run_id, total, cx);
        }
        true
    }

    /// The producer channel closed (producer finished,
    /// cancelled itself out, or died). If this run is still
    /// the Running one, every page that never landed counts
    /// as failed and the run finalizes — a dropped stream
    /// never hangs at "Exporting..." (legacy
    /// handle_export_stream_failed). Returns whether it
    /// finalized anything.
    pub(crate) fn finish_stream(&mut self, run_id: u64, cx: &mut Context<Self>) -> bool {
        let (total, done, failed) = match self.status {
            ExportRunStatus::Running {
                run_id: current,
                total,
                done,
                failed,
            } if current == run_id => (total, done, failed),
            _ => return false,
        };
        let remaining = total.saturating_sub(done);
        self.errors.push(format!(
            "export stream ended with {remaining} page(s) unfinished"
        ));
        self.status = ExportRunStatus::Running {
            run_id,
            total,
            done: total,
            failed: failed + remaining,
        };
        self.finalize(run_id, total, cx);
        true
    }

    /// Terminal transition once every page has landed (or
    /// the stream ended): legacy finish wording — saved>0
    /// completes (partial failures stay counters/errors
    /// only), saved==0 fails with the joined detail.
    fn finalize(&mut self, run_id: u64, total: usize, cx: &mut Context<Self>) {
        let (done, failed) = match self.status {
            ExportRunStatus::Running { done, failed, .. } => (done, failed),
            _ => return,
        };
        let saved = done.saturating_sub(failed);
        if saved == 0 {
            let detail = if self.errors.is_empty() {
                "No images saved.".to_string()
            } else {
                self.errors.join("; ")
            };
            self.status = ExportRunStatus::Failed {
                run_id,
                message: format!("Export failed: {detail}"),
            };
            cx.notify();
            cx.emit(ExportRunEvent::Failed {
                run_id,
                message: detail,
            });
        } else {
            self.status = ExportRunStatus::Completed {
                run_id,
                saved,
                total,
                failed,
            };
            cx.notify();
            cx.emit(ExportRunEvent::Finished {
                run_id,
                saved,
                total,
                failed,
            });
        }
    }
}

impl EventEmitter<ExportRunEvent> for ExportRun {}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use gpui_kit::{AppContext as _, Entity, RenderImage, Subscription, TestAppContext};

    use super::*;
    use crate::features::project::model::ProjectModel;
    use easyscanlate_model::{EntrySource, NewEntry};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-export-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba(rgba))
    }

    fn entry_snapshot(
        id: u64,
        image_id: ImageId,
        quad: Quad,
        text: &str,
        style: EntryStyle,
    ) -> ExportEntrySnapshot {
        ExportEntrySnapshot {
            id: EntryId(id),
            image_id,
            quad,
            text: text.to_string(),
            style,
        }
    }

    fn quad(x: f32, y: f32, w: f32, h: f32) -> Quad {
        Quad {
            points: [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        }
    }

    fn empty_snapshot() -> ExportSnapshot {
        ExportSnapshot {
            global_offsets: Vec::new(),
            owner_to_idx: HashMap::new(),
            owner_widths: Vec::new(),
            page_ids: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn page_job(
        idx: usize,
        image_id: ImageId,
        out_path: PathBuf,
        base: RgbaImage,
    ) -> ExportPageJob {
        ExportPageJob {
            idx,
            image_id,
            out_path,
            ext: "png".to_string(),
            base,
            base_error: None,
            inpaint: Vec::new(),
        }
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Families of the faces that actually shaped a buffer, deduped in
    /// paint order. Also returns whether every glyph is a real glyph
    /// (a missing-glyph `.notdef` is id 0).
    fn shaped_families(font_system: &FontSystem, buffer: &Buffer) -> (Vec<String>, bool) {
        let mut families = Vec::new();
        let mut all_defined = true;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                all_defined &= glyph.glyph_id != 0;
                let Some(face) = font_system.db().face(glyph.font_id) else {
                    all_defined = false;
                    continue;
                };
                let Some((family, _)) = face.families.first() else {
                    all_defined = false;
                    continue;
                };
                if !families.contains(family) {
                    families.push(family.clone());
                }
            }
        }
        (families, all_defined)
    }

    /// Issue #256 acceptance: the export rasterizer registers the bundled
    /// faces and shapes the default entry style in Anime Ace, while Hangul
    /// falls back to a non-primary face instead of tofu.
    #[test]
    fn export_uses_the_bundled_default_family_and_cjk_fallback() {
        let mut rasterizer = ExportRasterizer::new();
        let mut style = EntryStyle::default();
        style.font_family = None;

        let latin = shape_buffer(&mut rasterizer.font_system, "Hello", &style, 24.0, 300.0);
        let (latin_families, latin_defined) = shaped_families(&rasterizer.font_system, &latin);
        assert!(latin_defined, "Latin text shaped to real glyphs");
        assert_eq!(
            latin_families.first().map(String::as_str),
            Some(easyscanlate_model::ANIME_ACE_FAMILY),
            "legacy styles without a family use the viewer default"
        );

        let korean = shape_buffer(
            &mut rasterizer.font_system,
            "안녕하세요",
            &style,
            24.0,
            300.0,
        );
        let (korean_families, korean_defined) = shaped_families(&rasterizer.font_system, &korean);
        assert!(korean_defined, "Hangul shaped to real glyphs (no tofu)");
        assert!(
            korean_families
                .iter()
                .any(|family| family != easyscanlate_model::ANIME_ACE_FAMILY),
            "Hangul must shape through a fallback face, got {korean_families:?}"
        );
    }

    #[test]
    fn rasterize_composites_inpaint_and_entry_background() {
        let mut snapshot = empty_snapshot();
        snapshot.page_ids = vec![ImageId(7)];
        snapshot.global_offsets = vec![0.0];
        snapshot.owner_to_idx.insert(ImageId(7), 0);
        snapshot.owner_widths = vec![40.0];
        let mut bg_style = EntryStyle::default();
        bg_style.bg_color = [0, 0, 255, 255];
        bg_style.text_align = TextAlign::Left;
        snapshot.entries = vec![entry_snapshot(
            1,
            ImageId(7),
            quad(20.0, 20.0, 16.0, 16.0),
            "",
            bg_style,
        )];
        let mut rasterizer = ExportRasterizer::new();
        let patch = [([5.0, 5.0, 10.0, 10.0], solid(10, 10, [0, 200, 0, 255]))];
        let out = rasterizer.rasterize_page(
            solid(40, 40, [200, 30, 30, 255]),
            &patch,
            &snapshot,
            ImageId(7),
        );
        assert_eq!(
            out.get_pixel(2, 2).0,
            [200, 30, 30, 255],
            "base outside patch/box"
        );
        assert_eq!(
            out.get_pixel(10, 10).0,
            [0, 200, 0, 255],
            "inpaint patch composited"
        );
        assert_eq!(
            out.get_pixel(28, 28).0,
            [0, 0, 255, 255],
            "entry background painted"
        );
    }

    #[test]
    fn rasterize_draws_text_pixels_inside_the_box_only() {
        let mut snapshot = empty_snapshot();
        snapshot.page_ids = vec![ImageId(7)];
        snapshot.global_offsets = vec![0.0];
        snapshot.owner_to_idx.insert(ImageId(7), 0);
        snapshot.owner_widths = vec![60.0];
        let mut style = EntryStyle::default();
        style.bg_color = [255, 255, 255, 0];
        style.text_color = [0, 0, 0, 255];
        style.text_align = TextAlign::Left;
        style.auto_size = false;
        style.font_size = 14.0;
        style.font_family = None;
        snapshot.entries = vec![entry_snapshot(
            1,
            ImageId(7),
            quad(2.0, 2.0, 56.0, 24.0),
            "HELLO",
            style,
        )];
        let mut rasterizer = ExportRasterizer::new();
        let out = rasterizer.rasterize_page(
            solid(60, 40, [255, 255, 255, 255]),
            &[],
            &snapshot,
            ImageId(7),
        );
        let mut ink = 0usize;
        for y in 0..out.height() {
            for x in 0..out.width() {
                if out.get_pixel(x, y).0 != [255, 255, 255, 255] {
                    ink += 1;
                    assert!(
                        x >= 2 && x < 58 && y >= 2 && y < 26,
                        "text ink escaped the entry box at ({x},{y})"
                    );
                }
            }
        }
        assert!(ink > 20, "expected glyph ink in the box, got {ink}");
    }

    #[test]
    fn entries_for_page_maps_entries_spanning_the_seam() {
        let mut snapshot = empty_snapshot();
        snapshot.page_ids = vec![ImageId(1), ImageId(2)];
        snapshot.global_offsets = vec![0.0, 100.0];
        snapshot.owner_to_idx.insert(ImageId(1), 0);
        snapshot.owner_to_idx.insert(ImageId(2), 1);
        snapshot.owner_widths = vec![50.0, 50.0];
        snapshot.entries = vec![entry_snapshot(
            9,
            ImageId(1),
            quad(5.0, 90.0, 20.0, 20.0),
            "span",
            EntryStyle::default(),
        )];
        let page1 = snapshot.entries_for_page(ImageId(1), 50, 100);
        assert_eq!(page1.len(), 1);
        assert_eq!(page1[0].quad.bounds(), [5.0, 90.0, 25.0, 110.0]);
        let page2 = snapshot.entries_for_page(ImageId(2), 50, 100);
        assert_eq!(page2.len(), 1, "entry hangs onto page two");
        assert_eq!(page2[0].quad.bounds(), [5.0, -10.0, 25.0, 10.0]);
    }

    #[test]
    fn resolve_out_path_strips_id_prefix_and_dedups() {
        let folder = temp_dir("outpath");
        let (p1, ext1) =
            resolve_out_path(&folder, "images/42_page1.PNG", ImageId(42), &HashSet::new());
        assert_eq!(ext1, "png");
        assert_eq!(p1, folder.join("page1_export.png"));
        let mut reserved = HashSet::new();
        reserved.insert(p1.clone());
        let (p2, _) = resolve_out_path(&folder, "images/42_page1.PNG", ImageId(42), &reserved);
        assert_eq!(p2, folder.join("page1_export (1).png"));
        let (p3, ext3) = resolve_out_path(&folder, "photo.JPG", ImageId(7), &HashSet::new());
        assert_eq!(ext3, "jpg");
        assert_eq!(p3, folder.join("photo_export.jpg"));
        let (p4, ext4) = resolve_out_path(&folder, "noext", ImageId(7), &HashSet::new());
        assert_eq!(ext4, "png");
        assert_eq!(p4, folder.join("noext_export.png"));
    }

    #[test]
    fn render_image_tier_pixels_roundtrip() {
        // RenderImage frames are BGRA: [7, 8, 9] stores RGB (9, 8, 7).
        let frame = image::Frame::new(solid(3, 2, [7, 8, 9, 255]));
        let image = RenderImage::new(vec![frame]);
        let rgba = render_image_to_rgba(&image).expect("tier pixels extract");
        assert_eq!(rgba.dimensions(), (3, 2));
        assert_eq!(rgba.get_pixel(1, 1).0, [9, 8, 7, 255]);
    }

    #[test]
    fn streaming_producer_writes_pages_then_stops_on_cancel() {
        let dir = temp_dir("stream");
        let snapshot = empty_snapshot();
        let pages: Vec<ExportPageJob> = (0..3)
            .map(|i| {
                page_job(
                    i,
                    ImageId(i as u64 + 1),
                    dir.join(format!("p{i}_export.png")),
                    solid(8, 8, [10, 20, 30, 255]),
                )
            })
            .collect();
        let cancel = AtomicBool::new(false);
        let mut rasterizer = ExportRasterizer::new();
        let mut emitted: Vec<usize> = Vec::new();
        export_pages_streaming(pages, &snapshot, 5, &cancel, &mut rasterizer, |item| {
            assert!(
                item.result.is_ok(),
                "page {} failed: {:?}",
                item.idx,
                item.result
            );
            emitted.push(item.idx);
            if item.idx == 0 {
                cancel.store(true, Ordering::SeqCst);
            }
            true
        });
        assert_eq!(emitted, vec![0], "cancel stops the stream after page one");
        let first = image::open(dir.join("p0_export.png")).expect("first page written");
        assert_eq!((first.width(), first.height()), (8, 8));
        assert!(
            !dir.join("p1_export.png").exists(),
            "cancelled pages leave no final file"
        );
        assert!(!dir.join("p2_export.png").exists());
        assert!(
            dir_entries(&dir).iter().all(|n| !n.contains(".part-")),
            "no temp files left behind: {:?}",
            dir_entries(&dir)
        );
    }

    #[test]
    fn cancelled_export_page_leaves_no_file_at_all() {
        let dir = temp_dir("precancel");
        let snapshot = empty_snapshot();
        let job = page_job(
            0,
            ImageId(1),
            dir.join("x_export.png"),
            solid(8, 8, [1, 2, 3, 255]),
        );
        let cancel = AtomicBool::new(true);
        let mut rasterizer = ExportRasterizer::new();
        let err = export_page(&job, &snapshot, 1, &cancel, &mut rasterizer)
            .expect_err("pre-cancelled page must fail");
        assert_eq!(err, "export cancelled");
        assert!(!job.out_path.exists());
        assert!(
            dir_entries(&dir).is_empty(),
            "no temp file either: {:?}",
            dir_entries(&dir)
        );
    }

    #[test]
    fn failed_encode_leaves_no_partial_output() {
        let dir = temp_dir("encodefail");
        let snapshot = empty_snapshot();
        let missing_parent = dir.join("nope").join("x_export.png");
        let job = page_job(
            0,
            ImageId(1),
            missing_parent.clone(),
            solid(8, 8, [1, 2, 3, 255]),
        );
        let cancel = AtomicBool::new(false);
        let mut rasterizer = ExportRasterizer::new();
        let result = export_page(&job, &snapshot, 1, &cancel, &mut rasterizer);
        assert!(result.is_err(), "encode into a missing folder must fail");
        assert!(!missing_parent.exists(), "no partial final file");
        assert!(
            dir_entries(&dir).is_empty(),
            "no temp leftovers: {:?}",
            dir_entries(&dir)
        );
    }

    #[test]
    fn status_lines_match_legacy_wording() {
        let folder = Path::new("/tmp/out");
        assert_eq!(export_status_line(&ExportRunStatus::Idle, folder), "");
        assert_eq!(
            export_status_line(
                &ExportRunStatus::Running {
                    run_id: 1,
                    total: 4,
                    done: 1,
                    failed: 0
                },
                folder
            ),
            "Exporting 1 of 4 image(s)..."
        );
        assert_eq!(
            export_status_line(
                &ExportRunStatus::Running {
                    run_id: 1,
                    total: 4,
                    done: 2,
                    failed: 1
                },
                folder
            ),
            "Exporting 2 of 4 image(s)... (1 failed)"
        );
        assert_eq!(
            export_status_line(
                &ExportRunStatus::Completed {
                    run_id: 1,
                    saved: 3,
                    total: 4,
                    failed: 1
                },
                folder
            ),
            "Saved 3 image(s) to /tmp/out"
        );
        assert_eq!(
            export_status_line(&ExportRunStatus::Cancelled { run_id: 1 }, folder),
            "Export cancelled."
        );
        assert_eq!(
            export_status_line(
                &ExportRunStatus::Failed {
                    run_id: 1,
                    message: "Nothing to export.".into()
                },
                folder
            ),
            "Nothing to export."
        );
    }

    // ----- entity layer (GPUI context tests) -----

    #[derive(Default)]
    struct Recorder {
        events: Vec<ExportRunEvent>,
        _sub: Option<Subscription>,
    }

    impl Recorder {
        fn new(run: &Entity<ExportRun>, cx: &mut Context<Self>) -> Self {
            let sub = cx.subscribe(run, |this, _run, ev: &ExportRunEvent, _cx| {
                this.events.push(ev.clone());
            });
            Self {
                events: Vec::new(),
                _sub: Some(sub),
            }
        }
    }

    fn two_page_plan(dir: &Path) -> ExportPlan {
        ExportPlan {
            folder: dir.to_path_buf(),
            pages: vec![
                page_job(
                    0,
                    ImageId(1),
                    dir.join("a_export.png"),
                    solid(4, 4, [255, 0, 0, 255]),
                ),
                page_job(
                    1,
                    ImageId(2),
                    dir.join("b_export.png"),
                    solid(4, 4, [0, 255, 0, 255]),
                ),
            ],
            snapshot: empty_snapshot(),
        }
    }

    fn page_ok(run_id: u64, idx: usize, dir: &Path) -> ExportPageResult {
        ExportPageResult {
            run_id,
            idx,
            image_id: ImageId(idx as u64 + 1),
            result: Ok(dir.join(if idx == 0 {
                "a_export.png"
            } else {
                "b_export.png"
            })),
        }
    }

    fn recorder_events(cx: &mut TestAppContext, rec: &Entity<Recorder>) -> Vec<ExportRunEvent> {
        rec.update(cx, |r, _cx| r.events.clone())
    }

    /// An ExportRun already in Running state, injected
    /// directly instead of via start(): entity tests must
    /// not spawn real producer threads (each loads system
    /// fonts on a detached thread and contends with the
    /// sibling gated-producer timing tests). The producer
    /// core loop itself is covered synchronously by the
    /// streaming tests above.
    fn running_run(run_id: u64, total: usize, folder: &Path) -> ExportRun {
        ExportRun {
            run_id,
            status: ExportRunStatus::Running {
                run_id,
                total,
                done: 0,
                failed: 0,
            },
            folder: Some(folder.to_path_buf()),
            errors: Vec::new(),
            cancel: None,
            task: None,
        }
    }

    #[gpui_kit::test]
    fn empty_plan_records_nothing_to_export(cx: &mut TestAppContext) {
        let dir = temp_dir("emptyplan");
        let run = cx.new(|_| ExportRun::new());
        let started = run.update(cx, |run, cx| {
            run.start(
                ExportPlan {
                    folder: dir.clone(),
                    pages: Vec::new(),
                    snapshot: empty_snapshot(),
                },
                cx,
            )
        });
        assert_eq!(started, Some(1));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Failed {
                run_id: 1,
                message: "Nothing to export.".to_string()
            }
        );
        assert_eq!(
            run.update(cx, |run, _cx| export_status_line(run.status(), &dir)),
            "Nothing to export."
        );
    }

    #[gpui_kit::test]
    fn page_results_drive_progress_and_completion(cx: &mut TestAppContext) {
        let dir = temp_dir("progress");
        let run = cx.new(|_| running_run(1, 2, &dir));
        let rec = {
            let run2 = run.clone();
            cx.new(move |cx| Recorder::new(&run2, cx))
        };
        let run_id = 1;
        assert!(run.update(cx, |run, _cx| run.is_running()));

        let accepted = run.update(cx, |run, cx| {
            run.record_page_result(page_ok(run_id, 0, &dir), cx)
        });
        assert!(accepted);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Running {
                run_id,
                total: 2,
                done: 1,
                failed: 0
            }
        );

        let failed_item = ExportPageResult {
            run_id,
            idx: 1,
            image_id: ImageId(2),
            result: Err("b_export.png: boom".to_string()),
        };
        let accepted = run.update(cx, |run, cx| run.record_page_result(failed_item, cx));
        assert!(accepted);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Completed {
                run_id,
                saved: 1,
                total: 2,
                failed: 1
            }
        );
        assert_eq!(
            run.update(cx, |run, _cx| run.errors().to_vec()),
            vec!["b_export.png: boom"]
        );
        assert_eq!(
            run.update(cx, |run, _cx| export_status_line(run.status(), &dir)),
            format!("Saved 1 image(s) to {}", dir.display())
        );
        let events = recorder_events(cx, &rec);
        assert!(matches!(
            events[0],
            ExportRunEvent::PageFinished { done: 1, .. }
        ));
        assert!(matches!(
            events[1],
            ExportRunEvent::PageFailed { done: 2, .. }
        ));
        assert!(matches!(
            events[2],
            ExportRunEvent::Finished {
                saved: 1,
                failed: 1,
                ..
            }
        ));
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn all_pages_failed_finalizes_as_failed(cx: &mut TestAppContext) {
        let dir = temp_dir("allfail");
        let run = cx.new(|_| running_run(1, 2, &dir));
        let run_id = 1;
        for idx in 0..2 {
            let item = ExportPageResult {
                run_id,
                idx,
                image_id: ImageId(idx as u64 + 1),
                result: Err(format!("fail-{idx}")),
            };
            assert!(run.update(cx, |run, cx| run.record_page_result(item, cx)));
        }
        let status = run.update(cx, |run, _cx| run.status().clone());
        match status {
            ExportRunStatus::Failed { message, .. } => {
                assert!(message.starts_with("Export failed: "), "got: {message}");
                assert!(message.contains("fail-0") && message.contains("fail-1"));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn stale_results_are_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let dir = temp_dir("stale");
        let run = cx.new(|_| running_run(1, 2, &dir));
        let first = 1;
        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Cancelled { run_id: first }
        );
        // A fresh dispatch mints the next id and re-enters
        // Running (injected; see running_run).
        run.update(cx, |run, _cx| {
            run.run_id = 2;
            run.status = ExportRunStatus::Running {
                run_id: 2,
                total: 2,
                done: 0,
                failed: 0,
            };
        });
        let second = 2;
        assert_ne!(first, second);

        let stale = run.update(cx, |run, cx| {
            run.record_page_result(page_ok(first, 0, &dir), cx)
        });
        assert!(!stale, "the cancelled run's page result is stale");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Running {
                run_id: second,
                total: 2,
                done: 0,
                failed: 0
            }
        );

        assert!(run.update(cx, |run, cx| {
            run.record_page_result(page_ok(second, 0, &dir), cx)
        }));
        assert!(run.update(cx, |run, cx| {
            run.record_page_result(page_ok(second, 1, &dir), cx)
        }));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Completed { saved: 2, .. }
        ));
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn busy_run_rejects_a_second_start(cx: &mut TestAppContext) {
        let dir = temp_dir("busy");
        let run = cx.new(|_| running_run(1, 2, &dir));
        let second = run.update(cx, |run, cx| run.start(two_page_plan(&dir), cx));
        assert_eq!(second, None, "a running export owns the entity");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Running {
                run_id: 1,
                total: 2,
                done: 0,
                failed: 0
            }
        );
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn finish_stream_counts_unfinished_pages_as_failed(cx: &mut TestAppContext) {
        let dir = temp_dir("streamend");
        let run = cx.new(|_| running_run(1, 2, &dir));
        let run_id = 1;
        assert!(run.update(cx, |run, cx| {
            run.record_page_result(page_ok(run_id, 0, &dir), cx)
        }));
        assert!(run.update(cx, |run, cx| run.finish_stream(run_id, cx)));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Completed {
                run_id,
                saved: 1,
                total: 2,
                failed: 1
            }
        );
        assert!(
            !run.update(cx, |run, cx| run.finish_stream(run_id, cx)),
            "a second stream-end is stale"
        );
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn plan_builds_from_project_and_cache_with_decoded_base(cx: &mut TestAppContext) {
        let dir = temp_dir("planbuild");
        let src = dir.join("page1.png");
        solid(8, 8, [40, 50, 60, 255])
            .save(&src)
            .expect("fixture written");
        let folder = dir.join("out");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image(src.display().to_string(), 8.0, 8.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "hello".to_string(),
                        score: 0.9,
                        quad: quad(1.0, 1.0, 6.0, 6.0),
                    }],
                    cx,
                )
            })
            .expect("entries appended");
        let project = model.update(cx, |model, _cx| model.project().clone());
        let cache = cx.new(|_| PageCache::new());
        cache.update(cx, |cache, _cx| {
            cache.sync(project.images());
        });

        let plan = cache
            .update(cx, |cache, _cx| build_export_plan(&project, cache, &folder))
            .expect("plan builds");
        assert_eq!(plan.total(), 1);
        assert_eq!(plan.pages[0].image_id, image_id);
        assert_eq!(plan.pages[0].out_path, folder.join("page1_export.png"));
        assert_eq!(plan.pages[0].ext, "png");
        assert_eq!(plan.pages[0].base.dimensions(), (8, 8));
        assert!(plan.pages[0].base_error.is_none());
        assert_eq!(plan.snapshot.entries_for_page(image_id, 8, 8).len(), 1);
        assert_eq!(ids.len(), 1);
    }
}
