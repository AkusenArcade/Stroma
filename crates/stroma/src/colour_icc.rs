//! A client's own ICC profile as its surface's description
//! (`color-management-v1`'s ICC creator, `Feature::IccV2V4`): a matrix and
//! three curves, as programs that colour-manage by ICC give them (a photo's
//! Display P3, Adobe RGB), read into what Stroma decodes, the parametric
//! description the same pixels would have. Primaries are the profile's own,
//! from its colorants taken back from D50 (by its `chad`, else Bradford's
//! from D65); the curve one of those Stroma decodes (sRGB's, gamma 2.2,
//! linear) where all three channels are it within a step. Anything else (a
//! profile of tables alone, another curve, a grey one) is answered
//! `unsupported`, never shown wrong.

use std::{
    io,
    os::{fd::OwnedFd, unix::fs::FileExt},
    sync::Mutex,
};

use smithay::reexports::{
    wayland_protocols::wp::color_management::v1::server::wp_image_description_creator_icc_v1::{self, Error, WpImageDescriptionCreatorIccV1},
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource},
};

use crate::{
    App,
    colour::{Description, Tf, Xy},
};

/// The largest profile the protocol allows.
const LARGEST: u32 = 32 << 20;
/// How far a profile's curve may be from the one it is read as, in linear
/// light (0 to 1) at any of `SAMPLES` points: sRGB's curve and gamma 2.2
/// are at most 0.0025 apart, Adobe RGB's 2.19921875 within 0.0001 of 2.2.
const NEAR: f64 = 0.0015;
const SAMPLES: usize = 64;

/// Its profile's bytes, once set.
#[derive(Default)]
pub struct IccCreator(Mutex<Option<Vec<u8>>>);

/// D50 to D65 by Bradford, by rows: colorants back to a profile's own
/// white where it does not say how they were adapted.
const BRADFORD_D50_D65: [[f64; 3]; 3] = [[0.955_576_6, -0.023_039_3, 0.063_163_6], [-0.028_289_5, 1.009_941_6, 0.021_007_7], [0.012_298_2, -0.020_483_0, 1.329_909_8]];
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

fn apply(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

fn inverse(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let [[a, b, c], [d, e, f], [g, h, i]] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return None;
    }
    Some([
        [(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
        [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
        [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det],
    ])
}

fn xy(v: [f64; 3]) -> [f32; 2] {
    let sum = v[0] + v[1] + v[2];
    if sum.abs() < 1e-9 {
        return [0.0, 0.0];
    }
    [(v[0] / sum) as f32, (v[1] / sum) as f32]
}

/// A curve's value at `x` (0 to 1): a table, a gamma, or one of ICC's
/// parametric functions (types 0 to 4).
fn eval(curve: &moxcms::ToneReprCurve, x: f64) -> f64 {
    match curve {
        moxcms::ToneReprCurve::Lut(t) => match t.len() {
            0 => x,
            1 => x.powf(f64::from(t[0]) / 256.0),
            n => {
                let at = x.clamp(0.0, 1.0) * (n - 1) as f64;
                let i = (at as usize).min(n - 2);
                let (a, b) = (f64::from(t[i]) / 65535.0, f64::from(t[i + 1]) / 65535.0);
                a + (b - a) * (at - i as f64)
            }
        },
        moxcms::ToneReprCurve::Parametric(p) => {
            let p: Vec<f64> = p.iter().map(|v| f64::from(*v)).collect();
            let pow = |v: f64, g: f64| if v > 0.0 { v.powf(g) } else { 0.0 };
            match p.as_slice() {
                [g] => pow(x, *g),
                [g, a, b] => if x >= -b / a { pow(a * x + b, *g) } else { 0.0 },
                [g, a, b, c] => if x >= -b / a { pow(a * x + b, *g) + c } else { *c },
                [g, a, b, c, d] => if x >= *d { pow(a * x + b, *g) } else { c * x },
                [g, a, b, c, d, e, f, ..] => if x >= *d { pow(a * x + b, *g) + e } else { c * x + f },
                _ => x,
            }
        }
    }
}

fn srgb(x: f64) -> f64 {
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

/// The curve Stroma decodes that all three are, if one is.
fn named_curve(curves: [&moxcms::ToneReprCurve; 3]) -> Option<Tf> {
    type Curve = fn(f64) -> f64;
    let candidates: [(Tf, Curve); 3] = [(Tf::Srgb, srgb), (Tf::Gamma22, |x| x.powf(2.2)), (Tf::Linear, |x| x)];
    let off = |f: fn(f64) -> f64| {
        (0..SAMPLES)
            .map(|i| i as f64 / (SAMPLES - 1) as f64)
            .flat_map(|x| curves.map(|c| (eval(c, x) - f(x)).abs()))
            .fold(0.0, f64::max)
    };
    candidates.into_iter().map(|(tf, f)| (tf, off(f))).filter(|(_, d)| *d <= NEAR).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(tf, _)| tf)
}

/// A profile read as the description of what its pixels are.
pub fn description(bytes: &[u8]) -> Result<Description, String> {
    let p = moxcms::ColorProfile::new_from_slice(bytes).map_err(|e| format!("not a readable ICC profile: {e}"))?;
    if p.color_space != moxcms::DataColorSpace::Rgb {
        return Err("not an RGB profile".into());
    }
    if !matches!(p.profile_class, moxcms::ProfileClass::DisplayDevice | moxcms::ProfileClass::ColorSpace) {
        return Err("neither a display's nor a colour space's profile".into());
    }
    let (Some(r), Some(g), Some(b)) = (&p.red_trc, &p.green_trc, &p.blue_trc) else {
        return Err("a profile of tables alone".into());
    };
    let tf = named_curve([r, g, b]).ok_or("a curve Stroma does not decode")?;
    // The colorants are adapted to D50: back to the profile's own white,
    // by its `chad` where that is an adaptation (one that takes D50 back
    // to a daylight white; some writers put Bradford's cone matrix there
    // instead), else Bradford's from D65.
    let back = p
        .chromatic_adaptation
        .as_ref()
        .and_then(|chad| inverse(&chad.v))
        .filter(|m| {
            let w = apply(m, D50);
            let [x, y] = xy(w);
            (w[1] - 1.0).abs() < 0.02 && (f64::from(x) - 0.3127).abs() < 0.05 && (f64::from(y) - 0.329).abs() < 0.05
        })
        .unwrap_or(BRADFORD_D50_D65);
    let colorant = |c: moxcms::Xyzd| xy(apply(&back, [c.x, c.y, c.z]));
    let primaries: Xy = [colorant(p.red_colorant), colorant(p.green_colorant), colorant(p.blue_colorant), xy(apply(&back, D50))];
    if !crate::backend::edid::plausible(&primaries) {
        return Err("primaries that make no colour".into());
    }
    let named = crate::colour::NAMED.into_iter().find(|n| {
        crate::colour::named_primaries(*n).is_some_and(|q| q.iter().zip(&primaries).all(|(a, b)| (a[0] - b[0]).abs() < 0.002 && (a[1] - b[1]).abs() < 0.002))
    });
    let primaries = named.and_then(crate::colour::named_primaries).unwrap_or(primaries);
    Ok(Description { tf, primaries, named, ..Description::SDR })
}

/// The bytes `length` long at `offset` of a regular file (a memfd is
/// one): anything else could be waited on, the desktop with it.
fn read(fd: OwnedFd, offset: u32, length: u32) -> Result<Vec<u8>, (Error, String)> {
    let file = std::fs::File::from(fd);
    let meta = file.metadata().map_err(|e| (Error::BadFd, e.to_string()))?;
    if !meta.is_file() {
        return Err((Error::BadFd, "not a seekable file".into()));
    }
    if u64::from(offset) + u64::from(length) > meta.len() {
        return Err((Error::OutOfFile, "offset + length past the file's end".into()));
    }
    let mut bytes = vec![0; length as usize];
    file.read_exact_at(&mut bytes, u64::from(offset)).map_err(|e: io::Error| (Error::BadFd, e.to_string()))?;
    Ok(bytes)
}

impl Dispatch<WpImageDescriptionCreatorIccV1, IccCreator> for App {
    fn request(
        _: &mut App,
        _: &Client,
        object: &WpImageDescriptionCreatorIccV1,
        request: wp_image_description_creator_icc_v1::Request,
        creator: &IccCreator,
        _: &DisplayHandle,
        data: &mut DataInit<'_, App>,
    ) {
        use wp_image_description_creator_icc_v1::Request;
        match request {
            Request::SetIccFile { icc_profile, offset, length } => {
                let mut set = creator.0.lock().unwrap();
                if set.is_some() {
                    return object.post_error(Error::AlreadySet, "a profile is set already");
                }
                if length == 0 || length > LARGEST {
                    return object.post_error(Error::BadSize, "a profile is more than nothing and at most 32 MB");
                }
                match read(icc_profile, offset, length) {
                    Ok(bytes) => *set = Some(bytes),
                    Err((e, why)) => object.post_error(e, why),
                }
            }
            Request::Create { image_description } => {
                let Some(bytes) = creator.0.lock().unwrap().take() else {
                    return object.post_error(Error::IncompleteSet, "no profile set");
                };
                match description(&bytes) {
                    Ok(d) => crate::colour::describe(data, image_description, Some(d), false, ""),
                    Err(why) => {
                        log::debug!("an ICC description refused: {why}");
                        crate::colour::describe(data, image_description, None, false, &why);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_manager_v1::Primaries;

    fn read_back(p: moxcms::ColorProfile) -> Result<Description, String> {
        description(&p.encode().expect("encoded"))
    }

    /// Display P3 is P3's primaries over sRGB's curve; Adobe RGB its own
    /// over gamma 2.2; sRGB itself, sRGB.
    #[test]
    fn matrix_profiles_are_read_as_their_parametric_description() {
        let p3 = read_back(moxcms::ColorProfile::new_display_p3()).expect("P3 read");
        assert_eq!((p3.tf, p3.named), (Tf::Srgb, Some(Primaries::DisplayP3)), "{p3:?}");
        let adobe = read_back(moxcms::ColorProfile::new_adobe_rgb()).expect("Adobe RGB read");
        assert_eq!((adobe.tf, adobe.named), (Tf::Gamma22, Some(Primaries::AdobeRgb)), "{adobe:?}");
        let srgb = read_back(moxcms::ColorProfile::new_srgb()).expect("sRGB read");
        assert_eq!((srgb.tf, srgb.named), (Tf::Srgb, Some(Primaries::Srgb)));
        assert_eq!(srgb.for_genoma(), None, "sRGB needs no decoding");
    }

    /// A curve Stroma does not decode (ProPhoto's gamma 1.8) and a grey
    /// profile are refused.
    #[test]
    fn what_cannot_be_shown_right_is_refused() {
        assert!(read_back(moxcms::ColorProfile::new_pro_photo_rgb()).is_err());
        assert!(read_back(moxcms::ColorProfile::new_gray_with_gamma(2.2)).is_err());
        assert!(description(b"not a profile").is_err());
    }
}
