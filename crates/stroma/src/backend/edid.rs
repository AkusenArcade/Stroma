//! What a monitor's EDID says of HDR: whether it takes PQ, whether it
//! takes BT.2020, its luminance, and its own primaries (CTA-861.3 HDR
//! static metadata, CTA-861-G colorimetry, the base block's chromaticity).

/// A monitor's HDR, as its EDID tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hdr {
    /// It takes SMPTE ST 2084 (PQ).
    pub pq: bool,
    /// It takes BT.2020 RGB.
    pub bt2020: bool,
    /// Its peak, its frame-average peak and its black, cd/m²: what its
    /// maker says content should stay within (0 where it says nothing).
    pub max: f32,
    pub max_average: f32,
    pub min: f32,
    /// Red, green, blue and white, CIE 1931 x and y, from the base block.
    pub primaries: [[f32; 2]; 4],
}

impl Hdr {
    /// It can be driven in HDR as Stroma drives it.
    pub fn usable(&self) -> bool {
        self.pq && self.bt2020
    }
}

/// `edid` read, or None when it is not one.
pub fn hdr(edid: &[u8]) -> Option<Hdr> {
    if edid.len() < 128 || edid[0..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] {
        return None;
    }
    let mut out = Hdr { pq: false, bt2020: false, max: 0.0, max_average: 0.0, min: 0.0, primaries: primaries(edid) };
    for block in edid[128..].chunks_exact(128).take(usize::from(edid[126])) {
        // CTA-861: data blocks from byte 4 up to the detailed timings.
        if block[0] != 0x02 {
            continue;
        }
        let end = usize::from(block[2]).clamp(4, 127);
        let mut at = 4;
        while at < end {
            let (tag, len) = (block[at] >> 5, usize::from(block[at] & 0x1f));
            let data = &block[(at + 1).min(end)..(at + 1 + len).min(end)];
            at += 1 + len;
            // Extended tags (7): the first byte says which.
            if tag != 7 || data.is_empty() {
                continue;
            }
            match (data[0], &data[1..]) {
                // Colorimetry: BT.2020 RGB is bit 7.
                (5, [c, ..]) => out.bt2020 = c & 0x80 != 0,
                // HDR static metadata: EOTFs, descriptor types, then the
                // three luminance codes, each optional.
                (6, [eotfs, _, rest @ ..]) => {
                    out.pq = eotfs & 0x04 != 0;
                    let lum = |cv: u8| 50.0 * 2f32.powf(f32::from(cv) / 32.0);
                    if let Some(&cv) = rest.first() {
                        out.max = lum(cv);
                    }
                    if let Some(&cv) = rest.get(1) {
                        out.max_average = lum(cv);
                    }
                    if let Some(&cv) = rest.get(2) {
                        out.min = out.max * (f32::from(cv) / 255.0).powi(2) / 100.0;
                    }
                }
                _ => {}
            }
        }
    }
    Some(out)
}

/// Primaries an EDID can mean: each within the horseshoe's box, white
/// near the daylight whites, red, green and blue apart. Some panels leave
/// them zero, or fill them with a template.
pub fn plausible(p: &[[f32; 2]; 4]) -> bool {
    let [r, g, b, w] = *p;
    let inside = |c: [f32; 2]| c[0] > 0.0 && c[0] < 0.8 && c[1] > 0.0 && c[1] < 0.9;
    let area = ((g[0] - r[0]) * (b[1] - r[1]) - (b[0] - r[0]) * (g[1] - r[1])).abs() / 2.0;
    [r, g, b, w].into_iter().all(inside) && (w[0] - 0.3127).abs() < 0.05 && (w[1] - 0.329).abs() < 0.05 && area > 0.02 && r[0] > g[0] && g[1] > b[1]
}

/// The base block's chromaticity: ten bits each, the two low ones packed
/// in bytes 25 and 26.
fn primaries(e: &[u8]) -> [[f32; 2]; 4] {
    let (lo_rg, lo_bw) = (e[25], e[26]);
    let at = |hi: u8, lo: u8, shift: u8| f32::from((u16::from(hi) << 2) | u16::from((lo >> shift) & 3)) / 1024.0;
    [
        [at(e[27], lo_rg, 6), at(e[28], lo_rg, 4)],
        [at(e[29], lo_rg, 2), at(e[30], lo_rg, 0)],
        [at(e[31], lo_bw, 6), at(e[32], lo_bw, 4)],
        [at(e[33], lo_bw, 2), at(e[34], lo_bw, 0)],
    ]
}

/// The HDR_OUTPUT_METADATA blob (`struct hdr_output_metadata`, 32 bytes):
/// static metadata type 1, PQ, the monitor's own primaries as the
/// mastering display's and its luminance as the content's bounds, so it
/// tone-maps nothing Stroma did not send.
pub fn output_metadata(h: &Hdr) -> [u8; 32] {
    let mut b = [0u8; 32];
    // metadata_type (u32) = HDMI_STATIC_METADATA_TYPE1; then the
    // infoframe: eotf = 2 (SMPTE ST 2084), its metadata_type = 0.
    b[4] = 2;
    let mut at = 6;
    let mut put = |v: u16| {
        b[at..at + 2].copy_from_slice(&v.to_le_bytes());
        at += 2;
    };
    // Primaries and white in units of 0.00002.
    for [x, y] in h.primaries {
        put((x * 50_000.0).round() as u16);
        put((y * 50_000.0).round() as u16);
    }
    let max = if h.max > 0.0 { h.max } else { 1000.0 };
    // Max mastering luminance in cd/m², min in 0.0001 cd/m².
    put(max.round() as u16);
    put((h.min * 10_000.0).round().min(f32::from(u16::MAX)) as u16);
    // MaxCLL, MaxFALL.
    put(max.round() as u16);
    put((if h.max_average > 0.0 { h.max_average } else { max }).round() as u16);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A base block (header, chromaticity of sRGB) and a CTA block with
    /// colorimetry and HDR static metadata, as a 455 cd/m² monitor's.
    fn edid(colorimetry: u8, eotfs: u8) -> Vec<u8> {
        let mut e = vec![0u8; 256];
        e[0..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        e[25..35].copy_from_slice(&[0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54]);
        e[126] = 1;
        let cta = &mut e[128..];
        cta[0] = 0x02;
        cta[1] = 0x03;
        let blocks = [0xe3, 0x05, colorimetry, 0x01, 0xe6, 0x06, eotfs, 0x01, 0x66, 0x66, 0x1c];
        cta[4..4 + blocks.len()].copy_from_slice(&blocks);
        cta[2] = (4 + blocks.len()) as u8;
        e
    }

    #[test]
    fn a_monitor_that_takes_pq_and_bt2020_is_read() {
        let h = hdr(&edid(0xc0, 0x05)).expect("an EDID");
        assert!(h.usable());
        assert!((h.max - 455.5).abs() < 0.1, "{}", h.max);
        assert!((h.max_average - 455.5).abs() < 0.1);
        assert!((h.min - 0.055).abs() < 0.001, "{}", h.min);
        // sRGB's red and white, to the EDID's ten bits.
        assert!((h.primaries[0][0] - 0.64).abs() < 0.002 && (h.primaries[0][1] - 0.33).abs() < 0.002, "{:?}", h.primaries);
        assert!((h.primaries[3][0] - 0.3127).abs() < 0.002 && (h.primaries[3][1] - 0.329).abs() < 0.002);
    }

    /// sRGB's primaries are plausible; zeros, or white far from daylight,
    /// are not.
    #[test]
    fn only_plausible_primaries_are_a_panels() {
        assert!(plausible(&hdr(&edid(0, 0)).unwrap().primaries));
        assert!(!plausible(&[[0.0; 2]; 4]));
        assert!(!plausible(&[[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], [0.45, 0.41]]));
    }

    #[test]
    fn a_monitor_without_pq_or_bt2020_is_not_driven_in_hdr() {
        assert!(!hdr(&edid(0xc0, 0x01)).unwrap().usable());
        assert!(!hdr(&edid(0x40, 0x05)).unwrap().usable());
        assert_eq!(hdr(&[0; 64]), None);
    }

    #[test]
    fn the_metadata_blob_is_the_kernels_struct() {
        let h = hdr(&edid(0xc0, 0x05)).unwrap();
        let b = output_metadata(&h);
        assert_eq!(&b[0..6], &[0, 0, 0, 0, 2, 0]);
        let word = |i: usize| u16::from_le_bytes([b[6 + 2 * i], b[7 + 2 * i]]);
        // Red x 0.64 → 32 000 (to the EDID's precision); max 456 cd/m².
        assert!(word(0).abs_diff(32_000) < 100, "{}", word(0));
        assert_eq!(word(8), 456, "455.5 rounded");
        assert_eq!(word(10), 456);
        assert_eq!(&b[30..32], &[0, 0], "padding");
    }
}
