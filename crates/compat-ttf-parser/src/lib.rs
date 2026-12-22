//! The part of the ttf-parser 0.25 API that gpui 0.3.0 calls, built on skrifa.
//!
//! gpui uses `Face::parse(data, index).ok().and_then(|face| face.glyph_index(ch)).is_some()`
//! to decide whether a font can draw a character. Each rule here keeps ttf-parser 0.25.1's
//! answer for the same bytes: which files open as a face, and which character map answers.
//!
//! The face checks and the format 2 and 4 lookups follow ttf-parser 0.25.1, Copyright (c) 2018
//! Yevhenii Reizner, MIT licence (see `LICENSE-ttf-parser-MIT` in this crate).

use skrifa::raw::{tables::cmap::CmapSubtable, FontData, FontRead};

/// A glyph number inside one font face, as ttf-parser defines it.
#[repr(transparent)]
#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq, Default, Debug, Hash)]
pub struct GlyphId(pub u16);

/// Why font data could not be opened as a face. The messages are ttf-parser's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FaceParsingError {
    MalformedFont,
    UnknownMagic,
    FaceIndexOutOfBounds,
    NoHeadTable,
    NoHheaTable,
    NoMaxpTable,
}

impl std::fmt::Display for FaceParsingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FaceParsingError::MalformedFont => write!(f, "malformed font"),
            FaceParsingError::UnknownMagic => write!(f, "unknown magic"),
            FaceParsingError::FaceIndexOutOfBounds => write!(f, "face index is out of bounds"),
            FaceParsingError::NoHeadTable => write!(f, "the head table is missing or malformed"),
            FaceParsingError::NoHheaTable => write!(f, "the hhea table is missing or malformed"),
            FaceParsingError::NoMaxpTable => write!(f, "the maxp table is missing or malformed"),
        }
    }
}

impl std::error::Error for FaceParsingError {}

/// One font face: only its character map is kept, because that is all gpui reads.
#[derive(Clone, Copy, Debug)]
pub struct Face<'a> {
    cmap: Option<&'a [u8]>,
}

const MAGIC_TRUETYPE: u32 = 0x0001_0000;
const MAGIC_TRUE: u32 = 0x7472_7565; // "true", old Apple TrueType
const MAGIC_OPENTYPE: u32 = 0x4F54_544F; // "OTTO"
const MAGIC_COLLECTION: u32 = 0x7474_6366; // "ttcf"
const TABLE_RECORD_SIZE: usize = 16;

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn is_known_magic(magic: u32) -> bool {
    matches!(magic, MAGIC_TRUETYPE | MAGIC_TRUE | MAGIC_OPENTYPE | MAGIC_COLLECTION)
}

impl<'a> Face<'a> {
    /// Opens face `index` of a font file or collection.
    ///
    /// Accepts and rejects what ttf-parser 0.25.1 does: the file signature, the collection
    /// index, a readable table directory, and readable `head`, `hhea` and `maxp` tables.
    pub fn parse(data: &'a [u8], index: u32) -> Result<Self, FaceParsingError> {
        let magic = read_u32(data, 0).filter(|m| is_known_magic(*m));
        let magic = magic.ok_or(FaceParsingError::UnknownMagic)?;
        let mut offset = 4usize;
        if magic == MAGIC_COLLECTION {
            let faces = read_u32(data, 8).ok_or(FaceParsingError::MalformedFont)?;
            let offsets_len = (faces as usize)
                .checked_mul(4)
                .ok_or(FaceParsingError::MalformedFont)?;
            data.get(12..12 + offsets_len)
                .ok_or(FaceParsingError::MalformedFont)?;
            if index >= faces {
                return Err(FaceParsingError::FaceIndexOutOfBounds);
            }
            let face_offset = read_u32(data, 12 + index as usize * 4)
                .ok_or(FaceParsingError::MalformedFont)? as usize;
            // ttf-parser measures the face offset from where its reader stands, just past
            // the offset array, and fails when the face starts before that point.
            if face_offset < 12 + offsets_len || face_offset > data.len() {
                return Err(FaceParsingError::MalformedFont);
            }
            let face_magic = read_u32(data, face_offset).filter(|m| is_known_magic(*m));
            let face_magic = face_magic.ok_or(FaceParsingError::UnknownMagic)?;
            if face_magic == MAGIC_COLLECTION {
                return Err(FaceParsingError::UnknownMagic);
            }
            offset = face_offset + 4;
        } else if index != 0 {
            return Err(FaceParsingError::FaceIndexOutOfBounds);
        }

        let num_tables = read_u16(data, offset).ok_or(FaceParsingError::MalformedFont)?;
        // searchRange, entrySelector and rangeShift follow and are not read.
        let records_start = offset + 2 + 6;
        let records_end = records_start + usize::from(num_tables) * TABLE_RECORD_SIZE;
        let records = data
            .get(records_start..records_end)
            .ok_or(FaceParsingError::MalformedFont)?;

        // Like ttf-parser, a later record for the same tag replaces an earlier one.
        let (mut head, mut hhea, mut maxp, mut cmap) = (None, None, None, None);
        for record in records.chunks_exact(TABLE_RECORD_SIZE) {
            let start = read_u32(record, 8).unwrap_or(0) as usize;
            let length = read_u32(record, 12).unwrap_or(0) as usize;
            let Some(end) = start.checked_add(length) else {
                continue;
            };
            let table = data.get(start..end);
            match &record[0..4] {
                b"head" => head = table,
                b"hhea" => hhea = table,
                b"maxp" => maxp = table,
                b"cmap" => cmap = table,
                _ => {}
            }
        }

        if !head.is_some_and(head_is_valid) {
            return Err(FaceParsingError::NoHeadTable);
        }
        if !hhea.is_some_and(|t| t.len() >= 36) {
            return Err(FaceParsingError::NoHheaTable);
        }
        if !maxp.is_some_and(maxp_is_valid) {
            return Err(FaceParsingError::NoMaxpTable);
        }
        Ok(Face { cmap })
    }

    /// The glyph for `code_point`, from the first Unicode character map that has one.
    ///
    /// ttf-parser 0.25.1 walks the character maps in file order, skips those that are not
    /// Unicode, and stops at the first one it cannot read.
    pub fn glyph_index(&self, code_point: char) -> Option<GlyphId> {
        let cmap = self.cmap?;
        let count = read_u16(cmap, 2)?;
        cmap.get(4..4 + usize::from(count) * 8)?;
        for i in 0..usize::from(count) {
            let record = 4 + i * 8;
            let platform_id = read_u16(cmap, record)?;
            let encoding_id = read_u16(cmap, record + 2)?;
            let subtable_data = cmap.get(read_u32(cmap, record + 4)? as usize..)?;
            let format = read_u16(subtable_data, 0)?;
            if !matches!(format, 0 | 2 | 4 | 6 | 8 | 10 | 12 | 13 | 14) {
                return None;
            }
            // ttf-parser reads each map before checking it is Unicode, and stops at one it
            // cannot read. It never reads format 8. Formats 2 and 4 are read and looked up
            // here with ttf-parser's rules; skrifa does not map format 2, and for format 4
            // it returns glyphs of 32768 and above that ttf-parser drops.
            let own = match format {
                2 => Some(OwnMap::Format2(Format2::read(subtable_data)?)),
                4 => Some(OwnMap::Format4(Format4::read(subtable_data)?)),
                8 => None,
                _ => {
                    CmapSubtable::read(FontData::new(subtable_data)).ok()?;
                    None
                }
            };
            if !is_unicode(platform_id, encoding_id, format) {
                continue;
            }
            let found = match (format, own) {
                (_, Some(OwnMap::Format2(map))) => map.glyph(u32::from(code_point)),
                (_, Some(OwnMap::Format4(map))) => map.glyph(u32::from(code_point)),
                (8 | 14, _) => None,
                _ => CmapSubtable::read(FontData::new(subtable_data))
                    .ok()?
                    .map_codepoint(code_point)
                    .and_then(|glyph| u16::try_from(glyph.to_u32()).ok())
                    .map(GlyphId),
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

/// ttf-parser's rule: units per em in 16..=16384 and a known index-to-location format.
fn head_is_valid(head: &[u8]) -> bool {
    if head.len() < 54 {
        return false;
    }
    let units_per_em = read_u16(head, 18).unwrap_or(0);
    let index_to_location_format = read_u16(head, 50).unwrap_or(u16::MAX);
    (16..=16384).contains(&units_per_em) && index_to_location_format <= 1
}

/// ttf-parser's rule: version 0.5 or 1.0 and at least one glyph.
fn maxp_is_valid(maxp: &[u8]) -> bool {
    let version = read_u32(maxp, 0);
    let glyphs = read_u16(maxp, 4).unwrap_or(0);
    matches!(version, Some(0x0000_5000) | Some(0x0001_0000)) && glyphs != 0
}

/// Which character maps ttf-parser treats as Unicode.
fn is_unicode(platform_id: u16, encoding_id: u16, format: u16) -> bool {
    const PLATFORM_UNICODE: u16 = 0;
    const PLATFORM_WINDOWS: u16 = 3;
    match platform_id {
        PLATFORM_UNICODE => true,
        PLATFORM_WINDOWS if encoding_id == 1 => true,
        PLATFORM_WINDOWS => encoding_id == 10 && matches!(format, 12 | 13),
        _ => false,
    }
}

enum OwnMap<'a> {
    Format2(Format2<'a>),
    Format4(Format4<'a>),
}

/// A format 4 (segment mapping) map, read and looked up as ttf-parser 0.25.1 does.
struct Format4<'a> {
    data: &'a [u8],
    seg_count: usize,
}

impl<'a> Format4<'a> {
    const END_CODES_START: usize = 14;

    fn end_code(&self, i: usize) -> Option<u16> {
        read_u16(self.data, Self::END_CODES_START + i * 2)
    }
    fn start_code(&self, i: usize) -> Option<u16> {
        read_u16(self.data, Self::END_CODES_START + (self.seg_count + 1 + i) * 2)
    }
    fn id_delta(&self, i: usize) -> Option<i16> {
        read_u16(self.data, Self::END_CODES_START + (2 * self.seg_count + 1 + i) * 2).map(|v| v as i16)
    }
    fn id_range_offset_pos(&self) -> usize {
        Self::END_CODES_START + (3 * self.seg_count + 1) * 2
    }

    fn read(data: &'a [u8]) -> Option<Self> {
        let seg_count_x2 = read_u16(data, 6)?;
        if seg_count_x2 < 2 {
            return None;
        }
        let map = Format4 { data, seg_count: usize::from(seg_count_x2 / 2) };
        // End codes, a reserved pad, start codes, deltas and range offsets must all fit.
        data.get(..map.id_range_offset_pos() + map.seg_count * 2)?;
        Some(map)
    }

    fn glyph(&self, code_point: u32) -> Option<GlyphId> {
        let code_point = u16::try_from(code_point).ok()?;
        let (mut start, mut end) = (0usize, self.seg_count);
        while end > start {
            let index = (start + end) / 2;
            if self.end_code(index)? >= code_point {
                let start_value = self.start_code(index)?;
                if start_value > code_point {
                    end = index;
                    continue;
                }
                let range_offset_at = self.id_range_offset_pos() + index * 2;
                let id_range_offset = read_u16(self.data, range_offset_at)?;
                let id_delta = self.id_delta(index)?;
                if id_range_offset == 0 {
                    return Some(GlyphId(code_point.wrapping_add(id_delta as u16)));
                } else if id_range_offset == 0xFFFF {
                    return None;
                }
                let delta = u16::try_from((u32::from(code_point) - u32::from(start_value)) * 2).ok()?;
                // ttf-parser computes this position in 16 bits, wrapping.
                let pos = (range_offset_at as u16).wrapping_add(delta).wrapping_add(id_range_offset);
                let glyph = read_u16(self.data, usize::from(pos))?;
                if glyph == 0 {
                    return None;
                }
                // Through a signed 16-bit value, so glyphs of 32768 and above are dropped.
                return u16::try_from((glyph as i16).wrapping_add(id_delta)).ok().map(GlyphId);
            }
            start = index + 1;
        }
        None
    }
}

/// A format 2 (high-byte mapping) map, which skrifa does not look up. Reading and lookup
/// follow ttf-parser 0.25.1.
struct Format2<'a> {
    data: &'a [u8],
    sub_header_count: usize,
}

impl<'a> Format2<'a> {
    const KEYS_START: usize = 6;
    const SUB_HEADERS_START: usize = Self::KEYS_START + 256 * 2;
    const SUB_HEADER_SIZE: usize = 8;

    fn key(&self, n: usize) -> Option<u16> {
        read_u16(self.data, Self::KEYS_START + n * 2)
    }

    fn read(data: &'a [u8]) -> Option<Self> {
        data.get(Self::KEYS_START..Self::SUB_HEADERS_START)?;
        let mut map = Format2 { data, sub_header_count: 0 };
        for n in 0..256 {
            map.sub_header_count = map.sub_header_count.max(usize::from(map.key(n)? / 8) + 1);
        }
        let end = Self::SUB_HEADERS_START + map.sub_header_count * Self::SUB_HEADER_SIZE;
        data.get(Self::SUB_HEADERS_START..end)?;
        Some(map)
    }

    fn glyph(&self, code_point: u32) -> Option<GlyphId> {
        let code_point = u16::try_from(code_point).ok()?;
        let high_byte = usize::from(code_point >> 8);
        let low_byte = code_point & 0x00FF;
        let i = if code_point < 0xff { 0 } else { usize::from(self.key(high_byte)? / 8) };
        if i >= self.sub_header_count {
            return None;
        }
        let header = Self::SUB_HEADERS_START + i * Self::SUB_HEADER_SIZE;
        let first_code = read_u16(self.data, header)?;
        let entry_count = read_u16(self.data, header + 2)?;
        let id_delta = read_u16(self.data, header + 4)? as i16;
        let id_range_offset = read_u16(self.data, header + 6)?;
        let range_end = first_code.checked_add(entry_count)?;
        if low_byte < first_code || low_byte >= range_end {
            return None;
        }
        let index_offset = usize::from(low_byte - first_code) * 2;
        let at = Self::SUB_HEADERS_START + Self::SUB_HEADER_SIZE * (i + 1) - 2
            + usize::from(id_range_offset)
            + index_offset;
        let glyph = read_u16(self.data, at)?;
        if glyph == 0 {
            return None;
        }
        u16::try_from((i32::from(glyph) + i32::from(id_delta)) % 65536)
            .ok()
            .map(GlyphId)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_record(tag: &[u8; 4], offset: u32, length: u32) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&length.to_be_bytes());
        out
    }

    /// A one-face font with valid head, hhea and maxp, and a format 4 map from 'A' to glyph 7.
    fn small_font(platform_id: u16, encoding_id: u16) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let hhea = vec![0u8; 36];
        let mut maxp = 0x0000_5000u32.to_be_bytes().to_vec();
        maxp.extend_from_slice(&10u16.to_be_bytes());
        // format 4 with one segment for 'A' and the closing 0xFFFF segment.
        let mut sub: Vec<u8> = Vec::new();
        for v in [4u16, 32, 0, 4, 4, 1, 0, 0x41, 0xFFFF, 0, 0x41, 0xFFFF, 7u16.wrapping_sub(0x41), 1, 0, 0] {
            sub.extend_from_slice(&v.to_be_bytes());
        }
        let mut cmap: Vec<u8> = Vec::new();
        for v in [0u16, 1, platform_id, encoding_id] {
            cmap.extend_from_slice(&v.to_be_bytes());
        }
        cmap.extend_from_slice(&12u32.to_be_bytes());
        cmap.extend_from_slice(&sub);

        let tables: [(&[u8; 4], &Vec<u8>); 4] =
            [(b"cmap", &cmap), (b"head", &head), (b"hhea", &hhea), (b"maxp", &maxp)];
        let mut out = MAGIC_TRUETYPE.to_be_bytes().to_vec();
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&[0u8; 6]);
        let mut offset = 12 + 4 * 16;
        let mut body = Vec::new();
        for (tag, data) in tables {
            out.extend(table_record(tag, offset as u32, data.len() as u32));
            body.extend_from_slice(data);
            offset += data.len();
        }
        out.extend(body);
        out
    }

    #[test]
    fn finds_a_mapped_character_and_misses_an_unmapped_one() {
        let font = small_font(3, 1);
        let face = Face::parse(&font, 0).expect("face opens");
        assert_eq!(face.glyph_index('A'), Some(GlyphId(7)));
        assert_eq!(face.glyph_index('B'), None);
    }

    #[test]
    fn ignores_a_character_map_that_is_not_unicode() {
        let font = small_font(1, 0);
        let face = Face::parse(&font, 0).expect("face opens");
        assert_eq!(face.glyph_index('A'), None);
    }

    #[test]
    fn rejects_unknown_signature_index_and_missing_tables() {
        assert_eq!(Face::parse(b"abcd1234", 0).unwrap_err(), FaceParsingError::UnknownMagic);
        let font = small_font(3, 1);
        assert_eq!(Face::parse(&font, 1).unwrap_err(), FaceParsingError::FaceIndexOutOfBounds);
        let mut no_glyphs = font.clone();
        let maxp_at = no_glyphs.len() - 6;
        no_glyphs[maxp_at + 4..maxp_at + 6].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!(Face::parse(&no_glyphs, 0).unwrap_err(), FaceParsingError::NoMaxpTable);
        assert_eq!(FaceParsingError::NoHeadTable.to_string(), "the head table is missing or malformed");
    }

    #[test]
    fn format4_drops_glyphs_from_the_glyph_array_at_32768_and_above() {
        let mut sub: Vec<u8> = Vec::new();
        // One segment for 'A' and 'B' reading the glyph array, then the closing segment.
        for v in [4u16, 0, 0, 4, 4, 1, 0, 0x42, 0xFFFF, 0, 0x41, 0xFFFF, 0, 1, 4, 0, 53057, 300] {
            sub.extend_from_slice(&v.to_be_bytes());
        }
        let map = Format4::read(&sub).expect("map reads");
        assert_eq!(map.glyph(0x41), None);
        assert_eq!(map.glyph(0x42), Some(GlyphId(300)));
    }
}
