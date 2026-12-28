//! A plane's colour pipeline (Linux 6.19's `COLOR_PIPELINE`): steps the
//! display engine puts a buffer's pixels through on their way to the
//! screen. Stroma has it apply a monitor's ICC profile to a client's
//! buffer shown straight (crate::scanout), as genoma-render's pass applies
//! it to the frames Stroma draws: decoded, a matrix, encoded with gamma
//! 2.2, a curve a channel. A table profile has a cube in between, of more
//! nodes than the hardware's: drawn as always.
//!
//! What the pipeline does stays on the plane until it is told otherwise,
//! whoever has the screen: it is stopped before the monitor is let go of,
//! and cleared of what was left there when it is taken.

use std::{io, num::NonZeroU32, os::fd::{AsRawFd, OwnedFd}};

use genoma_render::Profile;
use smithay::{
    backend::drm::{DrmDevice, DrmDeviceFd},
    reexports::drm::control::{AtomicCommitFlags, Device as _, RawResourceHandle, ResourceHandle, atomic::AtomicModeReq, crtc, framebuffer, plane, property},
};

/// `DRM_CLIENT_CAP_PLANE_COLOR_PIPELINE`: without it the kernel does not
/// show the property.
const CAPABILITY: u64 = 7;

/// The kernel asked to show the planes' pipelines. Refused by one that has
/// none: there is none then (`Pipeline::of` says so).
pub fn ask(fd: &DrmDeviceFd) {
    use std::os::fd::AsFd;
    if let Err(e) = drm_ffi::set_capability(fd.as_fd(), CAPABILITY, true) {
        log::info!("no colour pipelines from the kernel ({e})");
    }
}

/// One step of a pipeline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Step(NonZeroU32);

impl From<RawResourceHandle> for Step {
    fn from(raw: RawResourceHandle) -> Step {
        Step(raw)
    }
}
impl From<Step> for RawResourceHandle {
    fn from(s: Step) -> RawResourceHandle {
        s.0
    }
}
impl From<Step> for u32 {
    fn from(s: Step) -> u32 {
        s.0.get()
    }
}
impl ResourceHandle for Step {
    /// `DRM_MODE_OBJECT_COLOROP`.
    const FFI_TYPE: u32 = 0xfafa_fafa;
}

/// A property of a step or a plane: its handle, its value now, and its
/// values by name where it is an enum.
struct Prop {
    handle: property::Handle,
    now: u64,
    named: Vec<(String, u64)>,
}

impl Prop {
    fn value(&self, name: &str) -> Option<u64> {
        self.named.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }
}

fn props<T: ResourceHandle>(drm: &DrmDevice, object: T) -> io::Result<Vec<(String, Prop)>> {
    let mut out = Vec::new();
    for (handle, now) in drm.get_properties(object)?.iter() {
        let info = drm.get_property(*handle)?;
        let named = match info.value_type() {
            property::ValueType::Enum(values) => {
                let (raw, named) = values.values();
                named.iter().zip(raw).map(|(n, v)| (n.name().to_string_lossy().into_owned(), *v)).collect()
            }
            _ => Vec::new(),
        };
        out.push((info.name().to_string_lossy().into_owned(), Prop { handle: *handle, now: *now, named }));
    }
    Ok(out)
}

fn take(props: &mut Vec<(String, Prop)>, name: &str) -> Option<Prop> {
    let i = props.iter().position(|(n, _)| n == name)?;
    Some(props.swap_remove(i).1)
}

/// What a step can be, as far as a profile asks.
#[derive(Debug, PartialEq)]
enum Kind {
    /// Fixed curves, by name.
    Curve(Vec<String>),
    Matrix,
    /// A table a channel, of so many entries.
    Table(u64),
    Other,
}

const GAMMA: &str = "Gamma 2.2";
const GAMMA_UNDONE: &str = "Gamma 2.2 Inverse";
const SRGB: &str = "sRGB EOTF";

/// The steps that decode, turn, encode and correct, in that order: the
/// first of each found on the way. Err where one is missing, or where a
/// step not needed cannot be passed over.
fn chosen(steps: &[(Kind, bool)]) -> Result<[usize; 4], &'static str> {
    let has = |k: &Kind, name: &str| matches!(k, Kind::Curve(names) if names.iter().any(|n| n == name));
    let wanted: [(&dyn Fn(&Kind) -> bool, &'static str); 4] = [
        (&|k| has(k, GAMMA), "no step that decodes gamma 2.2"),
        (&|k| *k == Kind::Matrix, "no matrix after it"),
        (&|k| has(k, GAMMA_UNDONE), "no step that encodes gamma 2.2 after them"),
        (&|k| matches!(k, Kind::Table(2..)), "no curves after them"),
    ];
    let mut found = Vec::new();
    for (i, (kind, passable)) in steps.iter().enumerate() {
        match wanted.get(found.len()) {
            Some((is, _)) if is(kind) => found.push(i),
            _ if *passable => {}
            _ => return Err("a step that cannot be passed over"),
        }
    }
    found.try_into().map_err(|f: Vec<usize>| wanted[f.len()].1)
}

/// A value as the matrix has it: 31.32 bits, the sign apart.
fn s31_32(v: f32) -> u64 {
    let magnitude = (f64::from(v.abs()) * (1u64 << 32) as f64).round() as u64;
    if v < 0.0 { magnitude | 1 << 63 } else { magnitude }
}

/// `drm_color_ctm_3x4`: by rows, the fourth column added.
fn matrix(m: &[[f32; 3]; 3]) -> [u64; 12] {
    std::array::from_fn(|i| if i % 4 == 3 { 0 } else { s31_32(m[i / 4][i % 4]) })
}

/// `drm_color_lut32`: `curves`, evenly spaced, in `size` entries.
fn table(curves: &[[f32; 4]], size: usize) -> Vec<[u32; 4]> {
    let last = curves.len() - 1;
    (0..size)
        .map(|i| {
            let at = i as f64 / (size - 1) as f64 * last as f64;
            let low = (at as usize).min(last.saturating_sub(1));
            let part = at - low as f64;
            std::array::from_fn(|c| {
                if c == 3 {
                    return 0;
                }
                let (a, b) = (f64::from(curves[low][c]), f64::from(curves[(low + 1).min(last)][c]));
                ((a + (b - a) * part).clamp(0.0, 1.0) * f64::from(u32::MAX)).round() as u32
            })
        })
        .collect()
}

/// The names of a plane's properties a flip sets.
struct PlaneProps {
    crtc: property::Handle,
    fb: property::Handle,
    src: [property::Handle; 4],
    dst: [property::Handle; 4],
    fence: Option<property::Handle>,
    pipeline: property::Handle,
}

/// A plane's pipeline that can apply a matrix profile.
pub struct Pipeline {
    plane: plane::Handle,
    props: PlaneProps,
    /// Its value of `COLOR_PIPELINE`.
    id: u64,
    /// What each step is told, whatever the profile: which are done and
    /// which passed over, and the curve that encodes.
    fixed: Vec<(Step, property::Handle, u64)>,
    /// The step that decodes: gamma 2.2, or sRGB's own curve.
    decode: (Step, property::Handle, u64, Option<u64>),
    matrix: (Step, property::Handle),
    table: (Step, property::Handle, usize),
}

impl Pipeline {
    /// The plane's first pipeline of use, or why there is none.
    pub fn of(drm: &DrmDevice, plane: plane::Handle) -> Result<Pipeline, String> {
        let mut of_plane = props(drm, plane).map_err(|e| e.to_string())?;
        let pipeline = take(&mut of_plane, "COLOR_PIPELINE").ok_or("no colour pipeline")?;
        let mut why = "no colour pipeline".to_owned();
        for id in pipeline.named.iter().map(|(_, v)| *v).filter(|v| *v != 0) {
            let mut need = |name: &str| take(&mut of_plane, name).map(|p| p.handle).ok_or_else(|| format!("no {name}"));
            match Self::read(drm, id) {
                Ok((fixed, decode, matrix, table)) => {
                    let props = PlaneProps {
                        crtc: need("CRTC_ID")?,
                        fb: need("FB_ID")?,
                        src: [need("SRC_X")?, need("SRC_Y")?, need("SRC_W")?, need("SRC_H")?],
                        dst: [need("CRTC_X")?, need("CRTC_Y")?, need("CRTC_W")?, need("CRTC_H")?],
                        fence: need("IN_FENCE_FD").ok(),
                        pipeline: pipeline.handle,
                    };
                    return Ok(Pipeline { plane, props, id, fixed, decode, matrix, table });
                }
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    #[allow(clippy::type_complexity)]
    fn read(drm: &DrmDevice, id: u64) -> Result<(Vec<(Step, property::Handle, u64)>, (Step, property::Handle, u64, Option<u64>), (Step, property::Handle), (Step, property::Handle, usize)), String> {
        let mut steps = Vec::new();
        let mut kinds = Vec::new();
        let mut next = id;
        while let Some(step) = u32::try_from(next).ok().and_then(NonZeroU32::new).map(Step) {
            // Longer than any: one that goes round.
            if steps.len() == 64 {
                return Err("a pipeline without an end".into());
            }
            let mut p = props(drm, step).map_err(|e| e.to_string())?;
            next = take(&mut p, "NEXT").map_or(0, |n| n.now);
            let kind = take(&mut p, "TYPE").and_then(|t| t.named.iter().find(|(_, v)| *v == t.now).map(|(n, _)| n.clone())).unwrap_or_default();
            let bypass = take(&mut p, "BYPASS");
            let size = take(&mut p, "SIZE").map_or(0, |s| s.now);
            let data = take(&mut p, "DATA");
            let curve = take(&mut p, "CURVE_1D_TYPE");
            kinds.push((
                match (kind.as_str(), &curve, &data) {
                    ("1D Curve", Some(c), _) => Kind::Curve(c.named.iter().map(|(n, _)| n.clone()).collect()),
                    ("3x4 Matrix", _, Some(_)) => Kind::Matrix,
                    ("1D LUT", _, Some(_)) => Kind::Table(size),
                    _ => Kind::Other,
                },
                bypass.is_some(),
            ));
            steps.push((step, bypass, data, curve, size));
        }
        let [decode, turn, encode, correct] = chosen(&kinds)?;
        let mut fixed = Vec::new();
        for (i, (step, bypass, ..)) in steps.iter().enumerate() {
            if let Some(b) = bypass {
                fixed.push((*step, b.handle, u64::from(![decode, turn, encode, correct].contains(&i))));
            }
        }
        let curve = |i: usize, name: &str| steps[i].3.as_ref().and_then(|c| Some((c.handle, c.value(name)?)));
        let data = |i: usize| steps[i].2.as_ref().map(|d| d.handle).ok_or("a step without data");
        let (handle, undone) = curve(encode, GAMMA_UNDONE).ok_or("no step that encodes")?;
        fixed.push((steps[encode].0, handle, undone));
        let (handle, gamma) = curve(decode, GAMMA).ok_or("no step that decodes")?;
        let srgb = curve(decode, SRGB).map(|(_, v)| v);
        Ok((fixed, (steps[decode].0, handle, gamma, srgb), (steps[turn].0, data(turn)?), (steps[correct].0, data(correct)?, steps[correct].4 as usize)))
    }

    /// `fb` on the plane at the next vertical blank, over the whole screen
    /// (`size`), once `fence` is signalled; and in the same flip the
    /// pipeline applying `profile` (with whether SDR is decoded with the
    /// piecewise sRGB curve), or doing nothing. The flip's end is told as
    /// any other's. Refused, nothing has changed.
    pub fn flip(&self, drm: &DrmDevice, crtc: crtc::Handle, fb: framebuffer::Handle, size: (u16, u16), fence: Option<&OwnedFd>, profile: Option<(&Profile, bool)>) -> io::Result<()> {
        let mut req = AtomicModeReq::new();
        let plane = RawResourceHandle::from(self.plane);
        let (w, h) = (u64::from(size.0), u64::from(size.1));
        req.add_raw_property(plane, self.props.crtc, u64::from(u32::from(crtc)));
        req.add_raw_property(plane, self.props.fb, u64::from(u32::from(fb)));
        // In 16.16 bits on the buffer's side.
        for (p, v) in self.props.src.iter().zip([0, 0, w << 16, h << 16]) {
            req.add_raw_property(plane, *p, v);
        }
        for (p, v) in self.props.dst.iter().zip([0, 0, w, h]) {
            req.add_raw_property(plane, *p, v);
        }
        if let (Some(p), Some(f)) = (self.props.fence, fence) {
            req.add_raw_property(plane, p, f.as_raw_fd() as u64);
        }
        let mut blobs = Vec::new();
        let made = match profile {
            None => {
                req.add_raw_property(plane, self.props.pipeline, 0);
                Ok(())
            }
            Some((profile, srgb)) => self.told(drm, &mut req, profile, srgb, &mut blobs),
        };
        let done = made.and_then(|()| drm.atomic_commit(AtomicCommitFlags::PAGE_FLIP_EVENT | AtomicCommitFlags::NONBLOCK, req));
        // The plane's state holds its own references once committed.
        for b in blobs {
            let _ = drm.destroy_property_blob(b);
        }
        done
    }

    fn told(&self, drm: &DrmDevice, req: &mut AtomicModeReq, profile: &Profile, srgb: bool, blobs: &mut Vec<u64>) -> io::Result<()> {
        let unfit = |why: &'static str| io::Error::new(io::ErrorKind::Unsupported, why);
        let (m, curves) = profile.stages().ok_or_else(|| unfit("a profile made of tables"))?;
        let (step, handle, gamma, piecewise) = self.decode;
        let decode = if srgb { piecewise.ok_or_else(|| unfit("no step that decodes sRGB's own curve"))? } else { gamma };
        req.add_raw_property(step.into(), handle, decode);
        for (step, handle, value) in &self.fixed {
            req.add_raw_property((*step).into(), *handle, *value);
        }
        let mut kept = |data: &[u8]| -> io::Result<u64> {
            use std::os::fd::AsFd;
            // The kernel only reads it; the call asks for it as its own.
            let mut data = data.to_vec();
            let id = u64::from(drm_ffi::mode::create_property_blob(drm.as_fd(), &mut data)?.blob_id);
            blobs.push(id);
            Ok(id)
        };
        let m: Vec<u8> = matrix(m).iter().flat_map(|v| v.to_ne_bytes()).collect();
        let t: Vec<u8> = table(curves, self.table.2).iter().flatten().flat_map(|v| v.to_ne_bytes()).collect();
        req.add_raw_property(self.matrix.0.into(), self.matrix.1, kept(&m)?);
        req.add_raw_property(self.table.0.into(), self.table.1, kept(&t)?);
        req.add_raw_property(self.plane.into(), self.props.pipeline, self.id);
        Ok(())
    }
}

/// The plane's pipeline doing nothing, now: whatever it was told is let go.
/// Nothing is asked of a plane that has none, or whose does nothing.
pub fn bypass(drm: &DrmDevice, plane: plane::Handle) {
    let Some(p) = props(drm, plane).ok().and_then(|mut p| take(&mut p, "COLOR_PIPELINE")).filter(|p| p.now != 0) else { return };
    let mut req = AtomicModeReq::new();
    req.add_raw_property(plane.into(), p.handle, 0);
    match drm.atomic_commit(AtomicCommitFlags::empty(), req) {
        Ok(()) => log::info!("a plane's colour pipeline stopped"),
        Err(e) => log::warn!("a plane's colour pipeline left as it is: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(names: &[&str]) -> Kind {
        Kind::Curve(names.iter().map(|n| (*n).to_owned()).collect())
    }

    /// The pipeline of an RX 9070 (Linux 7.4), as its kernel tells it.
    fn amd() -> Vec<(Kind, bool)> {
        let decode = || curve(&[SRGB, "PQ 125 EOTF", "BT.2020 Inverse OETF", GAMMA]);
        vec![
            (Kind::Other, true),
            (decode(), true),
            (Kind::Other, true),
            (Kind::Matrix, true),
            (curve(&["sRGB Inverse EOTF", "PQ 125 Inverse EOTF", "BT.2020 OETF", GAMMA_UNDONE]), true),
            (Kind::Table(4096), true),
            (Kind::Other, true),
            (decode(), true),
            (Kind::Table(4096), true),
        ]
    }

    #[test]
    fn a_profiles_steps_are_found_in_order() {
        assert_eq!(chosen(&amd()), Ok([1, 3, 4, 5]));
        // A step always done, that a profile does not ask for.
        let mut stuck = amd();
        stuck[2].1 = false;
        assert!(chosen(&stuck).is_err());
        // No matrix between the curves.
        let mut without = amd();
        without.remove(3);
        assert_eq!(chosen(&without), Err("no matrix after it"));
        assert!(chosen(&[]).is_err());
    }

    #[test]
    fn values_are_written_as_the_kernel_reads_them() {
        assert_eq!(s31_32(1.0), 1 << 32);
        assert_eq!(s31_32(-0.5), 1 << 63 | 1 << 31);
        let m = matrix(&[[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 2.0]]);
        assert_eq!((m[0], m[3], m[5], m[10], m[11]), (1 << 32, 0, 1 << 63 | 1 << 32, 2 << 32, 0));
        let ramp = [[0.0, 1.0, 0.0, 1.0], [1.0, 0.0, 0.5, 1.0]];
        let t = table(&ramp, 3);
        assert_eq!((t[0], t[2]), ([0, u32::MAX, 0, 0], [u32::MAX, 0, 1 << 31, 0]));
        assert_eq!(t[1], [1 << 31, 1 << 31, 1 << 30, 0]);
    }

    /// The steps as the hardware does them, on numbers: what the pass of
    /// the renderer gives, to less than a step of ten bits.
    #[test]
    fn the_steps_give_what_the_renderers_pass_gives() {
        let Some(profile) = std::env::var_os("STROMA_TEST_ICC").map(|p| Profile::read(&std::fs::read(p).unwrap()).unwrap()) else { return };
        let (m, curves) = profile.stages().expect("a matrix profile");
        let (m, t) = (matrix(m), table(curves, 4096));
        let real = |v: u64| (v & !(1 << 63)) as f64 / (1u64 << 32) as f64 * if v >> 63 == 1 { -1.0 } else { 1.0 };
        let mut worst = 0.0f64;
        for n in 0..32 * 32 * 32 {
            let c = [n % 32, n / 32 % 32, n / 1024].map(|v| v as f32 / 31.0);
            for srgb in [false, true] {
                let l = c.map(|e| {
                    let e = f64::from(e);
                    if !srgb { e.powf(2.2) } else if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
                });
                let pass = profile.apply(c, srgb);
                for r in 0..3 {
                    let v: f64 = (0..3).map(|k| real(m[r * 4 + k]) * l[k]).sum();
                    let at = v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 4095.0;
                    let i = (at as usize).min(4094);
                    let (a, b) = (f64::from(t[i][r]), f64::from(t[i + 1][r]));
                    let out = (a + (b - a) * (at - i as f64)) / f64::from(u32::MAX);
                    worst = worst.max((out - f64::from(pass[r])).abs());
                }
            }
        }
        assert!(worst < 1.0 / 1023.0, "{worst}");
    }

    /// `STROMA_TEST_CARD` (`/dev/dri/card0`): its first plane with a
    /// pipeline read, and, where no compositor has the card, what a
    /// profile tells it taken by the kernel in a commit that only tests.
    /// Nothing is shown or changed.
    #[test]
    fn a_kernel_takes_what_a_profile_tells() {
        let (Some(card), Some(icc)) = (std::env::var_os("STROMA_TEST_CARD"), std::env::var_os("STROMA_TEST_ICC")) else { return };
        let profile = Profile::read(&std::fs::read(icc).unwrap()).unwrap();
        let file = std::fs::OpenOptions::new().read(true).write(true).open(card).unwrap();
        let fd = DrmDeviceFd::new(smithay::utils::DeviceFd::from(OwnedFd::from(file)));
        let (drm, _events) = DrmDevice::new(fd.clone(), false).unwrap();
        ask(&fd);
        let planes = drm.plane_handles().unwrap();
        let read: Vec<_> = planes.iter().map(|p| Pipeline::of(&drm, *p)).collect();
        let p = read.iter().find_map(|r| r.as_ref().ok()).expect("a plane with a pipeline of use");
        println!("plane {:?}: decode {:?}, matrix {:?}, table {:?}, fixed {:?}", p.plane, p.decode, p.matrix, p.table, p.fixed);
        for srgb in [false, true] {
            let (mut req, mut blobs) = (AtomicModeReq::new(), Vec::new());
            p.told(&drm, &mut req, &profile, srgb, &mut blobs).unwrap();
            println!("srgb {srgb}: {:?}", drm.atomic_commit(AtomicCommitFlags::TEST_ONLY, req));
            for b in blobs {
                drm.destroy_property_blob(b).unwrap();
            }
        }
    }
}
