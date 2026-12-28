//! Hollow Knight: Silksong draws each language with its own font bundle. The
//! fallback fonts in the replaced language's bundle receive Arabic glyphs, as
//! signed distance fields in the layout TextMeshPro expects.
use crate::unity::{Assets, Bundle, MONO_BEHAVIOUR};
use ab_glyph::{Font, FontRef, GlyphId, PxScale, ScaleFont, point};
use std::collections::BTreeMap;

pub(crate) const NAME: &str = "Hollow Knight: Silksong";
const ATLAS: usize = 1024;
const PADDING: usize = 5;
const SUPERSAMPLE: usize = 4;
const RENDER_SIZE: f32 = 90.0;

/// Characters per line that fit the box showing a line, and whether that box
/// needs right alignment (as tuned in the reference mod).
pub(crate) fn layout_of(sheet: &str, key: &str) -> (usize, bool) {
    let key = key.to_ascii_uppercase();
    let shop = ["SHOP", "_ITEM_", "MERCHANT", "FORGE_", "POUCH", "CHARM"].iter().any(|m| key.contains(m));
    if matches!(sheet, "Tools" | "UI" | "Shop") || (key.contains("_DESC") && shop) {
        (24, true)
    } else if matches!(sheet, "Quests" | "Lore" | "Inspect" | "Journal") || ["_DESC", "_WALL", "_INV"].iter().any(|m| key.contains(m)) {
        (30, false)
    } else {
        (usize::MAX, false)
    }
}

/// Font bundle and asset prefix of the languages that do not share English fonts.
pub(crate) fn font_bundle(language: &str) -> Option<(String, &'static str)> {
    let prefix = match language {
        "RU" => "russian",
        "KO" => "korean",
        "JA" => "japanese",
        "ZH" => "chinese",
        _ => return None,
    };
    Some((format!("StreamingAssets/aa/StandaloneWindows64/fonts_assets_{prefix}.bundle"), prefix))
}

/// x, y, width, height, x offset, y offset, advance, scale.
type Glyph = [f32; 8];

/// Squared distance from every cell to the nearest `inside` cell, one axis at
/// a time (Felzenszwalb and Huttenlocher).
fn squared_distance(inside: impl Fn(usize) -> bool, width: usize, height: usize) -> Vec<f32> {
    fn line(f: &[f32], out: &mut [f32]) {
        let (mut v, mut z) = (vec![0usize; f.len()], vec![f32::NEG_INFINITY; f.len() + 1]);
        let mut k = 0;
        z[1] = f32::INFINITY;
        let cross = |q: usize, p: usize| {
            ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q as f32 - p as f32))
        };
        for q in 1..f.len() {
            let mut s = cross(q, v[k]);
            while s <= z[k] {
                k -= 1;
                s = cross(q, v[k]);
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
        }
        k = 0;
        for (q, out) in out.iter_mut().enumerate() {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            *out = (q as f32 - v[k] as f32).powi(2) + f[v[k]];
        }
    }
    const FAR: f32 = 1e7;
    let mut grid: Vec<f32> = (0..width * height).map(|i| if inside(i) { 0.0 } else { FAR }).collect();
    let (mut column, mut out) = (vec![0.0; height], vec![0.0; height]);
    for x in 0..width {
        for y in 0..height {
            column[y] = grid[y * width + x];
        }
        line(&column, &mut out);
        for y in 0..height {
            grid[y * width + x] = out[y];
        }
    }
    let mut out = vec![0.0; width];
    for row in grid.chunks_exact_mut(width) {
        line(row, &mut out);
        row.copy_from_slice(&out);
    }
    grid
}

struct Tile {
    width: usize,
    pixels: Vec<u8>,
    /// Width, height, x offset, y offset of the ink.
    ink: [f32; 4],
}

fn render(font: &FontRef, id: GlyphId, scale: PxScale, bold: f32) -> Option<Tile> {
    let ss = SUPERSAMPLE as i32;
    let outline = font.outline_glyph(id.with_scale_and_position(scale, point(0.0, 0.0)))?;
    let bounds = outline.px_bounds();
    let mut ink = Vec::new();
    outline.draw(|x, y, coverage| {
        if coverage >= 0.5 {
            ink.push((x as i32 + bounds.min.x as i32, y as i32 + bounds.min.y as i32));
        }
    });
    // The ink box, widened to whole output pixels around the pen position.
    let low = |v: i32| v.div_euclid(ss) * ss;
    let (min_x, max_x) = (low(ink.iter().map(|p| p.0).min()?), low(ink.iter().map(|p| p.0).max()?) + ss);
    let (min_y, max_y) = (low(ink.iter().map(|p| p.1).min()?), low(ink.iter().map(|p| p.1).max()?) + ss);
    let pad = PADDING as i32 * ss;
    let (width, height) = ((max_x - min_x + 2 * pad) as usize, (max_y - min_y + 2 * pad) as usize);
    let mut mask = vec![false; width * height];
    for (x, y) in ink {
        mask[(y - min_y + pad) as usize * width + (x - min_x + pad) as usize] = true;
    }
    let to_ink = squared_distance(|i| mask[i], width, height);
    let to_edge = squared_distance(|i| !mask[i], width, height);
    let (columns, rows) = (width / SUPERSAMPLE, height / SUPERSAMPLE);
    let mut pixels = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let mut sum = 0.0;
            for y in 0..SUPERSAMPLE {
                for x in 0..SUPERSAMPLE {
                    let at = (row * SUPERSAMPLE + y) * width + column * SUPERSAMPLE + x;
                    let distance = to_edge[at].sqrt() - to_ink[at].sqrt() + bold;
                    sum += (128.0 + distance / pad as f32 * 127.0).clamp(0.0, 255.0);
                }
            }
            pixels.push((sum / (SUPERSAMPLE * SUPERSAMPLE) as f32).round() as u8);
        }
    }
    let ss = ss as f32;
    let ink = [(max_x - min_x) as f32 / ss, (max_y - min_y) as f32 / ss, min_x as f32 / ss, -min_y as f32 / ss];
    Some(Tile { width: columns, pixels, ink })
}

/// Top-down atlas and glyph table.
fn atlas(font: &FontRef, bold: f32) -> Result<(Vec<u8>, BTreeMap<u32, Glyph>), String> {
    let units = font.units_per_em().ok_or("the font has no size information")?;
    let scale = PxScale::from(RENDER_SIZE * SUPERSAMPLE as f32 * font.height_unscaled() / units);
    let scaled = font.as_scaled(scale);
    let mut pixels = vec![0u8; ATLAS * ATLAS];
    let mut glyphs = BTreeMap::new();
    let mut drawn: BTreeMap<GlyphId, Glyph> = BTreeMap::new();
    let (mut x, mut y, mut shelf) = (1, 1, 0);
    // Joined forms, plain letters (the same glyphs) + tanween fath `ً` (U+064B), digits and punctuation.
    let codes = [0xFE80..=0xFEFC, 0x20..=0x20, 0x621..=0x64B, 0x660..=0x669, 0x60C..=0x60C, 0x61B..=0x61B,
        0x61F..=0x61F, 0xAB..=0xAB, 0xBB..=0xBB, 0x2013..=0x2014, 0x2026..=0x2026];
    for code in codes.into_iter().flatten() {
        let Some(id) = char::from_u32(code).map(|c| font.glyph_id(c)).filter(|id| id.0 != 0) else { continue };
        if let Some(glyph) = drawn.get(&id) {
            glyphs.insert(code, *glyph);
            continue;
        }
        let advance = scaled.h_advance(id) / SUPERSAMPLE as f32;
        let glyph = match render(font, id, scale, bold) {
            None => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, advance.max(14.0), 1.0],
            Some(tile) => {
                let height = tile.pixels.len() / tile.width;
                if x + tile.width + 1 > ATLAS {
                    (x, y, shelf) = (1, y + shelf + 1, 0);
                }
                if y + height + 1 > ATLAS || tile.width + 2 > ATLAS {
                    return Err("the Arabic font does not fit the game's font texture".into());
                }
                for (row, line) in tile.pixels.chunks_exact(tile.width).enumerate() {
                    let at = (y + row) * ATLAS + x;
                    pixels[at..at + tile.width].copy_from_slice(line);
                }
                let [w, h, left, top] = tile.ink;
                let glyph = [(x + PADDING) as f32, (y + PADDING) as f32, w, h, left, top, advance, 1.0];
                x += tile.width + 1;
                shelf = shelf.max(height);
                glyph
            }
        };
        drawn.insert(id, glyph);
        glyphs.insert(code, glyph);
    }
    Ok((pixels, glyphs))
}

/// Byte positions inside a TextMeshPro font asset.
struct Layout {
    info: usize,
    glyphs: usize,
    /// After the kerning table.
    rest: usize,
    fallbacks: usize,
}

fn layout(raw: &[u8]) -> Result<Layout, String> {
    let mut cur = crate::pak::Cur::new(raw, 28);
    let mut string = |skip: usize| {
        let len = cur.u32()? as usize;
        cur.take(len.next_multiple_of(4))?;
        cur.take(skip)?;
        Ok::<_, String>(cur.pos)
    };
    string(4 + 12 + 8)?;
    let info = string(0)?;
    cur.take(18 * 4 + 12)?;
    let glyphs = cur.pos;
    let count = cur.u32()? as usize;
    cur.take(count * 36)?;
    let count = cur.u32()? as usize;
    cur.take(count * 12)?;
    let rest = cur.pos;
    cur.take(12)?;
    Ok(Layout { info, glyphs, rest, fallbacks: cur.pos })
}

fn with_glyphs(raw: &[u8], glyphs: &BTreeMap<u32, Glyph>, size: f32, line_height: f32) -> Result<Vec<u8>, String> {
    let layout = layout(raw)?;
    let mut out = raw[..layout.glyphs].to_vec();
    let mut set = |field: usize, value: [u8; 4]| {
        let at = layout.info + field * 4;
        out[at..at + 4].copy_from_slice(&value);
    };
    set(2, (glyphs.len() as u32).to_le_bytes());
    for (field, value) in [
        (0, size), (1, 1.0), (3, line_height), (4, 0.0), (5, 56.0), (6, 44.0), (7, -26.0),
        (15, PADDING as f32), (16, ATLAS as f32), (17, ATLAS as f32),
    ] {
        set(field, value.to_le_bytes());
    }
    out.extend((glyphs.len() as u32).to_le_bytes());
    for (code, glyph) in glyphs {
        out.extend(code.to_le_bytes());
        out.extend(glyph.iter().flat_map(|v| v.to_le_bytes()));
    }
    out.extend(0u32.to_le_bytes());
    out.extend(&raw[layout.rest..]);
    Ok(out)
}

fn with_fallback(raw: &[u8], id: i64) -> Result<Vec<u8>, String> {
    let at = layout(raw)?.fallbacks;
    let mut cur = crate::pak::Cur::new(raw, at);
    let count = cur.u32()?;
    let known = cur.take(count as usize * 12)?;
    if known.chunks_exact(12).any(|p| p[4..] == id.to_le_bytes()) {
        return Ok(raw.to_vec());
    }
    let mut out = raw[..at].to_vec();
    out.extend((count + 1).to_le_bytes());
    out.extend(known);
    out.extend(0u32.to_le_bytes());
    out.extend(id.to_le_bytes());
    out.extend(&raw[cur.pos..]);
    Ok(out)
}

/// Put Arabic into the fallback fonts of a language's bundle.
pub(crate) fn add_font(bundle: &[u8], prefix: &str, font: &[u8]) -> Result<Vec<u8>, String> {
    let font = FontRef::try_from_slice(font).map_err(|e| e.to_string())?;
    let mut bundle = Bundle::parse(bundle)?;
    let [(.., data), (.., textures)] = bundle.files.as_mut_slice() else {
        return Err("the font bundle has an unexpected layout".into());
    };
    if textures.len() < 2 * ATLAS * ATLAS {
        return Err("the font bundle has unexpected textures".into());
    }
    let assets = Assets::parse(data)?;
    let mut by_name = BTreeMap::new();
    for object in assets.objects.iter().filter(|o| o.class == MONO_BEHAVIOUR) {
        let mut cur = crate::pak::Cur::new(assets.object(data, object)?, 28);
        let name = cur.u32().and_then(|len| cur.take(len as usize)).unwrap_or_default();
        by_name.insert(String::from_utf8_lossy(name).into_owned(), object);
    }
    // The title texture comes first in the bundle.
    for (slot, (style, bold, size, line_height)) in
        [("title", 2.4, 58.0, 72.0), ("body", 1.4, 64.0, 76.0)].into_iter().enumerate()
    {
        let find = |name: String| by_name.get(&name).copied().ok_or_else(|| format!("the game's font {name} is missing"));
        let main = find(format!("{prefix}_{style}"))?;
        let fallback = find(format!("{prefix}_{style}_fallback"))?;
        let (pixels, glyphs) = atlas(&font, bold)?;
        let new = with_glyphs(assets.object(data, fallback)?, &glyphs, size, line_height)?;
        assets.replace(data, fallback, &new)?;
        let new = with_fallback(assets.object(data, main)?, fallback.id)?;
        assets.replace(data, main, &new)?;
        // Textures are stored bottom-up.
        for (row, line) in pixels.chunks_exact(ATLAS).rev().enumerate() {
            let at = slot * ATLAS * ATLAS + row * ATLAS;
            textures[at..at + ATLAS].copy_from_slice(line);
        }
    }
    Ok(bundle.write())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_are_exact() {
        let ink = [(1usize, 1usize), (6, 3)];
        let found = squared_distance(|i| ink.contains(&(i % 8, i / 8)), 8, 5);
        for (i, value) in found.iter().enumerate() {
            let near = ink.iter().map(|(x, y)| (x.abs_diff(i % 8).pow(2) + y.abs_diff(i / 8).pow(2)) as f32);
            assert_eq!(*value, near.fold(f32::MAX, f32::min));
        }
    }

    #[test]
    fn the_arabic_font_fits_the_texture() {
        let font = FontRef::try_from_slice(include_bytes!("../../../fonts/Amiri-Regular.ttf")).unwrap();
        let (pixels, glyphs) = atlas(&font, 2.4).unwrap();
        // A joined form and its plain letter share one drawing.
        assert_eq!(glyphs[&0x628], glyphs[&0xFE8F]);
        let [x, y, w, h, ..] = glyphs[&0xFE8F];
        assert!(w > 10.0 && h > 10.0);
        let ink = (y as usize..(y + h) as usize)
            .flat_map(|row| &pixels[row * ATLAS + x as usize..row * ATLAS + (x + w) as usize])
            .filter(|p| **p > 128)
            .count();
        assert!(ink > 100);
    }
}
