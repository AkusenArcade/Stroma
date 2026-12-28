//! `color-management-v1`: clients say what their pixels are (HDR games,
//! video), and learn what each screen is. A screen in HDR is described as
//! PQ over BT.2020 with its SDR white as reference white, which is how a
//! game finds HDR there; an SDR screen as sRGB, its panel's own primaries
//! (its EDID's) as its target.
//!
//! Parametric descriptions, with the curves Stroma decodes: sRGB, gamma
//! 2.2, PQ and extended linear (Windows' scRGB too); any primaries, named
//! or not. A client's ICC profile is read into the same where it is a
//! matrix and one of those curves (`crate::colour_icc`). Version 1: what Mesa's Vulkan HDR and mpv use.
//! A description in force on a surface goes with its buffers to Genoma,
//! which decodes them into the screens' common space (`genoma_render::Colour`).

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use smithay::reexports::{
    wayland_protocols::wp::color_management::v1::server::{
        wp_color_management_output_v1::{self, WpColorManagementOutputV1},
        wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
        wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
        wp_color_manager_v1::{self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1},
        wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
        wp_image_description_info_v1::WpImageDescriptionInfoV1,
        wp_image_description_v1::{self, Cause, WpImageDescriptionV1},
    },
    wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
        backend::ObjectId,
        protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    },
};

use crate::App;

/// The curves Stroma decodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tf {
    Srgb,
    Gamma22,
    Pq,
    Linear,
}

impl Tf {
    fn named(t: TransferFunction) -> Option<Tf> {
        match t {
            TransferFunction::Srgb | TransferFunction::ExtSrgb => Some(Tf::Srgb),
            TransferFunction::Gamma22 => Some(Tf::Gamma22),
            TransferFunction::St2084Pq => Some(Tf::Pq),
            TransferFunction::ExtLinear => Some(Tf::Linear),
            _ => None,
        }
    }

    fn name(self) -> TransferFunction {
        match self {
            Tf::Srgb => TransferFunction::Srgb,
            Tf::Gamma22 => TransferFunction::Gamma22,
            Tf::Pq => TransferFunction::St2084Pq,
            Tf::Linear => TransferFunction::ExtLinear,
        }
    }
}

/// Red, green, blue and white, CIE 1931 xy.
pub type Xy = [[f32; 2]; 4];

pub const SRGB: Xy = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], [0.3127, 0.3290]];
pub const BT2020: Xy = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], [0.3127, 0.3290]];

pub(crate) fn named_primaries(p: Primaries) -> Option<Xy> {
    Some(match p {
        Primaries::Srgb => SRGB,
        Primaries::Bt2020 => BT2020,
        Primaries::DisplayP3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.3127, 0.3290]],
        Primaries::DciP3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.314, 0.351]],
        Primaries::AdobeRgb => [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06], [0.3127, 0.3290]],
        Primaries::PalM | Primaries::Ntsc => [[0.630, 0.340], [0.310, 0.595], [0.155, 0.070], [0.3127, 0.3290]],
        Primaries::Pal => [[0.64, 0.33], [0.29, 0.60], [0.15, 0.06], [0.3127, 0.3290]],
        Primaries::GenericFilm => [[0.681, 0.319], [0.243, 0.692], [0.145, 0.049], [0.310, 0.316]],
        Primaries::Cie1931Xyz => [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0], [1.0 / 3.0, 1.0 / 3.0]],
        _ => return None,
    })
}

pub(crate) const NAMED: [Primaries; 10] = [
    Primaries::Srgb,
    Primaries::PalM,
    Primaries::Pal,
    Primaries::Ntsc,
    Primaries::GenericFilm,
    Primaries::Bt2020,
    Primaries::Cie1931Xyz,
    Primaries::DciP3,
    Primaries::DisplayP3,
    Primaries::AdobeRgb,
];

/// What a description says, as Stroma uses it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Description {
    pub tf: Tf,
    pub primaries: Xy,
    /// The protocol's name for them, where they have one.
    pub named: Option<Primaries>,
    /// Minimum, maximum and reference white, cd/m².
    pub luminances: [f32; 3],
    /// The luminance of a signal of 1 after decoding, cd/m²: 10 000 for
    /// PQ, 80 for scRGB, the maximum otherwise.
    pub unit: f32,
    /// What a screen is (output descriptions only): its own primaries and
    /// luminance range.
    pub target: Option<(Xy, [f32; 2])>,
    pub max_cll: Option<f32>,
    pub max_fall: Option<f32>,
}

impl Description {
    /// SDR as every untagged buffer is: sRGB primaries, gamma 2.2 (an SDR
    /// screen's), white at 80 cd/m².
    pub const SDR: Description =
        Description { tf: Tf::Gamma22, primaries: SRGB, named: Some(Primaries::Srgb), luminances: [0.2, 80.0, 80.0], unit: 80.0, target: None, max_cll: None, max_fall: None };

    /// An SDR screen whose panel's own primaries are known: told as its
    /// target, so a program that matches colours (mpv's gamut mapping)
    /// knows what the screen can show; the signal stays sRGB, its range
    /// SDR's.
    pub fn sdr_on(panel: Option<Xy>) -> Description {
        Description { target: panel.map(|p| (p, [Description::SDR.luminances[0], Description::SDR.luminances[1]])), ..Description::SDR }
    }

    /// A screen as Stroma drives it: SDR, or PQ over BT.2020 with SDR white
    /// as reference, its panel's primaries and range as target.
    pub fn of_screen(hdr: Option<(f32, crate::backend::edid::Hdr)>) -> Description {
        match hdr {
            None => Description::SDR,
            Some((sdr_white, caps)) => Description {
                tf: Tf::Pq,
                primaries: BT2020,
                named: Some(Primaries::Bt2020),
                luminances: [0.005, 10_000.0, sdr_white],
                unit: 10_000.0,
                target: Some((caps.primaries, [caps.min.max(0.0001), if caps.max > 0.0 { caps.max } else { 1000.0 }])),
                max_cll: None,
                max_fall: None,
            },
        }
    }

    /// HDR content, as `hdr = "auto"` turns a screen to HDR for: PQ or
    /// linear light (scRGB), brighter than its reference white, or of a
    /// peak it does not tell (Umbriel's rule: a MaxCLL at or below
    /// reference white stays SDR; none or zero is unknown).
    pub fn is_hdr(&self) -> bool {
        matches!(self.tf, Tf::Pq | Tf::Linear) && self.max_cll.is_none_or(|c| c <= 0.0 || c > self.luminances[2])
    }

    /// Its buffers as Genoma decodes them: nothing to do for SDR in sRGB
    /// primaries, else the curve, the primaries taken to BT.709, and the
    /// light scaled so its reference white lands on SDR white.
    pub fn for_genoma(&self) -> Option<genoma_render::Colour> {
        let sdr = matches!(self.tf, Tf::Srgb | Tf::Gamma22) && self.primaries == SRGB;
        if sdr {
            return None;
        }
        Some(genoma_render::Colour {
            transfer: match self.tf {
                Tf::Srgb => genoma_render::Transfer::Srgb,
                Tf::Gamma22 => genoma_render::Transfer::Gamma22,
                Tf::Pq => genoma_render::Transfer::Pq,
                Tf::Linear => genoma_render::Transfer::Linear,
            },
            to_bt709: to_bt709(&self.primaries),
            scale: self.unit / self.luminances[2].max(0.01),
        })
    }
}

/// The matrix (by rows) taking linear RGB in `p` to linear BT.709, white
/// to white (no adaptation: every named white but DCI's is D65).
pub fn to_bt709(p: &Xy) -> [[f32; 3]; 3] {
    let to_xyz = |p: &Xy| -> [[f64; 3]; 3] {
        let col = |[x, y]: [f32; 2]| {
            let (x, y) = (f64::from(x), f64::from(y));
            [x / y, 1.0, (1.0 - x - y) / y]
        };
        let (r, g, b, w) = (col(p[0]), col(p[1]), col(p[2]), col(p[3]));
        let m = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
        let s = mul_v(&inverse(&m), w);
        [[m[0][0] * s[0], m[0][1] * s[1], m[0][2] * s[2]], [m[1][0] * s[0], m[1][1] * s[1], m[1][2] * s[2]], [m[2][0] * s[0], m[2][1] * s[1], m[2][2] * s[2]]]
    };
    let m = mul(&inverse(&to_xyz(&SRGB)), &to_xyz(p));
    m.map(|row| row.map(|v| v as f32))
}

fn mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn mul_v(a: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i][0] * v[0] + a[i][1] * v[1] + a[i][2] * v[2])
}

fn inverse(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let k = 1.0 / det;
    [
        [(e * i - f * h) * k, (c * h - b * i) * k, (b * f - c * e) * k],
        [(f * g - d * i) * k, (a * i - c * g) * k, (c * d - a * f) * k],
        [(d * h - e * g) * k, (b * g - a * h) * k, (a * e - b * d) * k],
    ]
}

/// An image description object: what it says (None: failed), whether
/// `get_information` may be asked of it, and its identity.
pub struct Described {
    desc: Option<Description>,
    info: bool,
}

/// A parametric creator's parameters so far.
#[derive(Default)]
pub struct Params {
    tf: Option<Tf>,
    primaries: Option<(Xy, Option<Primaries>)>,
    luminances: Option<[f32; 3]>,
    mastering: bool,
    mastering_luminance: bool,
    max_cll: Option<f32>,
    max_fall: Option<f32>,
}

#[derive(Default)]
pub struct Colour {
    /// Surfaces with a colour object, a description set or unset waiting
    /// for the surface's commit, and the ones in force.
    taken: HashSet<ObjectId>,
    pending: HashMap<ObjectId, Option<Description>>,
    pub current: HashMap<ObjectId, Description>,
    /// Output and feedback objects, told when what they describe changes;
    /// and what each screen was last described as.
    outputs: Vec<(WpColorManagementOutputV1, WlOutput)>,
    feedbacks: Vec<(WpColorManagementSurfaceFeedbackV1, WlSurface)>,
    screens: HashMap<String, Description>,
}

static IDENTITY: AtomicU32 = AtomicU32::new(1);

/// What a surface's buffers are, as Genoma decodes them, kept with the
/// surface: None for SDR.
struct InForce(Mutex<Option<genoma_render::Colour>>);

/// What `surface`'s buffers are, for Genoma (None: SDR, nothing to do).
pub fn of_surface(surface: &WlSurface) -> Option<genoma_render::Colour> {
    smithay::wayland::compositor::with_states(surface, |s| s.data_map.get::<InForce>().and_then(|c| *c.0.lock().unwrap()))
}

impl Colour {
    pub fn new(dh: &DisplayHandle) -> Colour {
        dh.create_global::<App, WpColorManagerV1, _>(1, ());
        Colour::default()
    }

    /// The surface committed: a description set or unset since is in
    /// force now, and kept with the surface for its buffers
    /// (`of_surface`). True when it changed.
    pub fn commit(&mut self, surface: &WlSurface) -> bool {
        let Some(asked) = self.pending.remove(&surface.id()) else { return false };
        let changed = match asked {
            Some(d) => self.current.insert(surface.id(), d) != Some(d),
            None => self.current.remove(&surface.id()).is_some(),
        };
        let genoma = asked.and_then(|d| d.for_genoma());
        smithay::wayland::compositor::with_states(surface, |s| {
            s.data_map.insert_if_missing_threadsafe(|| InForce(Mutex::new(None)));
            *s.data_map.get::<InForce>().expect("inserted").0.lock().unwrap() = genoma;
        });
        changed
    }

    fn forget(&mut self, surface: &ObjectId) {
        self.taken.remove(surface);
        self.pending.remove(surface);
        self.current.remove(surface);
    }
}

impl App {
    /// The screen a description is asked for: its head's, as driven; a
    /// monitor in `hdr = "auto"` that can take HDR is told as HDR while it
    /// still runs in SDR, as Umbriel does, so a game (Proton) finds HDR
    /// before it goes fullscreen with it. Its HDR content meanwhile is
    /// compressed into SDR, as every HDR window on an SDR screen.
    fn screen_description(&self, head: Option<usize>) -> Description {
        let Some(h) = head.and_then(|i| self.heads.get(i)) else { return Description::SDR };
        if let Some(driven) = self.backend.hdr_of(&h.name) {
            return Description::of_screen(Some(driven));
        }
        let m = self.config.config().monitors.iter().find(|m| m.name == h.name);
        match (m.filter(|m| m.hdr == stroma_config::Hdr::Auto).and_then(stroma_config::MonitorConfig::hdr_params), self.backend.hdr_able(&h.name)) {
            (Some(p), Some(caps)) => Description::of_screen(Some((p.sdr_white, caps))),
            _ => Description::sdr_on(self.backend.panel(&h.name)),
        }
    }

    /// A head's fullscreen window shows HDR content: its surface, or one
    /// of its subsurfaces, described so (`Description::is_hdr`).
    pub fn hdr_shown(&self, head: usize) -> bool {
        let Some(win) = self.fullscreen_window(head).and_then(|id| self.windows.get(&id)) else { return false };
        let hdr = std::cell::Cell::new(false);
        smithay::wayland::compositor::with_surface_tree_downward(
            win.toplevel.wl_surface(),
            (),
            |_, _, ()| smithay::wayland::compositor::TraversalAction::DoChildren(()),
            |s, _, ()| hdr.set(hdr.get() || self.colour.current.get(&s.id()).is_some_and(Description::is_hdr)),
            |_, _, ()| !hdr.get(),
        );
        hdr.get()
    }

    /// The head a surface shows on: its window's, its layer's, else the
    /// first.
    fn head_of_surface(&self, surface: &WlSurface) -> Option<usize> {
        let root = smithay::wayland::compositor::get_parent(surface).map_or_else(|| surface.clone(), |p| {
            let mut top = p;
            while let Some(up) = smithay::wayland::compositor::get_parent(&top) {
                top = up;
            }
            top
        });
        self.window_of(&root).map(|w| self.head_of_window(w)).or_else(|| self.head_of_layer(&root)).or((!self.heads.is_empty()).then_some(0))
    }

    /// Screens whose description changed (HDR on or off, another SDR
    /// white): their output objects and the feedback of surfaces on them
    /// told.
    pub fn colour_changed(&mut self) {
        let now: HashMap<String, Description> = (0..self.heads.len()).map(|i| (self.heads[i].name.clone(), self.screen_description(Some(i)))).collect();
        if now == self.colour.screens {
            return;
        }
        let changed: HashSet<String> = now.iter().filter(|(n, d)| self.colour.screens.get(*n) != Some(*d)).map(|(n, _)| n.clone()).collect();
        self.colour.screens = now;
        self.colour.outputs.retain(|(o, _)| o.is_alive());
        self.colour.feedbacks.retain(|(f, s)| f.is_alive() && s.is_alive());
        for (o, wl) in &self.colour.outputs {
            if self.head_of_wl_output(wl).is_some_and(|h| changed.contains(&self.heads[h].name)) {
                o.image_description_changed();
            }
        }
        for (f, s) in &self.colour.feedbacks {
            if self.head_of_surface(s).is_some_and(|h| changed.contains(&self.heads[h].name)) {
                f.preferred_changed(IDENTITY.fetch_add(1, Ordering::Relaxed));
            }
        }
    }
}

/// A new image description object, ready (or failed when `desc` is None).
pub(crate) fn describe(data: &mut DataInit<'_, App>, id: New<WpImageDescriptionV1>, desc: Option<Description>, info: bool, why: &str) {
    let d = data.init(id, Described { desc, info });
    match desc {
        Some(_) => d.ready(IDENTITY.fetch_add(1, Ordering::Relaxed)),
        None => d.failed(Cause::Unsupported, why.to_owned()),
    }
}

impl GlobalDispatch<WpColorManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<WpColorManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let m = data.init(resource, ());
        m.supported_intent(RenderIntent::Perceptual);
        for f in [Feature::IccV2V4, Feature::Parametric, Feature::SetPrimaries, Feature::SetLuminances, Feature::SetMasteringDisplayPrimaries, Feature::ExtendedTargetVolume, Feature::WindowsScrgb] {
            m.supported_feature(f);
        }
        for t in [TransferFunction::Srgb, TransferFunction::ExtSrgb, TransferFunction::Gamma22, TransferFunction::St2084Pq, TransferFunction::ExtLinear] {
            m.supported_tf_named(t);
        }
        for p in NAMED {
            m.supported_primaries_named(p);
        }
        m.done();
    }
}

impl Dispatch<WpColorManagerV1, ()> for App {
    fn request(app: &mut App, _: &Client, manager: &WpColorManagerV1, request: wp_color_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        use wp_color_manager_v1::Request;
        match request {
            Request::GetOutput { id, output } => {
                let o = data.init(id, output.clone());
                app.colour.outputs.push((o, output));
            }
            Request::GetSurface { id, surface } => {
                if !app.colour.taken.insert(surface.id()) {
                    manager.post_error(wp_color_manager_v1::Error::SurfaceExists, "the surface has a colour management object already");
                    return;
                }
                data.init(id, surface);
            }
            Request::GetSurfaceFeedback { id, surface } => {
                let f = data.init(id, surface.clone());
                app.colour.feedbacks.push((f, surface));
            }
            Request::CreateIccCreator { obj } => {
                data.init(obj, crate::colour_icc::IccCreator::default());
            }
            Request::CreateParametricCreator { obj } => {
                data.init(obj, Mutex::new(Params::default()));
            }
            Request::CreateWindowsScrgb { image_description } => {
                // 1.0 is 80 cd/m², reference white 203 (BT.2408).
                let d = Description { tf: Tf::Linear, primaries: SRGB, named: Some(Primaries::Srgb), luminances: [0.0, 10_000.0, 203.0], unit: 80.0, target: None, max_cll: None, max_fall: None };
                describe(data, image_description, Some(d), false, "");
            }
            Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, WlOutput> for App {
    fn request(app: &mut App, _: &Client, _: &WpColorManagementOutputV1, request: wp_color_management_output_v1::Request, output: &WlOutput, _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        if let wp_color_management_output_v1::Request::GetImageDescription { image_description } = request {
            match app.head_of_wl_output(output) {
                Some(h) => {
                    let d = app.screen_description(Some(h));
                    describe(data, image_description, Some(d), true, "");
                }
                None => {
                    let d = data.init(image_description, Described { desc: None, info: false });
                    d.failed(Cause::NoOutput, "the output is gone".to_owned());
                }
            }
        }
    }

    fn destroyed(app: &mut App, _: smithay::reexports::wayland_server::backend::ClientId, gone: &WpColorManagementOutputV1, _: &WlOutput) {
        app.colour.outputs.retain(|(o, _)| o != gone);
    }
}

impl Dispatch<WpColorManagementSurfaceV1, WlSurface> for App {
    fn request(app: &mut App, _: &Client, object: &WpColorManagementSurfaceV1, request: wp_color_management_surface_v1::Request, surface: &WlSurface, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        use wp_color_management_surface_v1::{Error, Request};
        if !surface.is_alive() && !matches!(request, Request::Destroy) {
            object.post_error(Error::Inert, "the surface is gone");
            return;
        }
        match request {
            Request::SetImageDescription { image_description, render_intent } => {
                if !matches!(render_intent, WEnum::Value(RenderIntent::Perceptual)) {
                    object.post_error(Error::RenderIntent, "only the perceptual intent is supported");
                    return;
                }
                let Some(d) = image_description.data::<Described>().and_then(|d| d.desc) else {
                    object.post_error(Error::ImageDescription, "the image description is not ready");
                    return;
                };
                app.colour.pending.insert(surface.id(), Some(d));
            }
            Request::UnsetImageDescription => {
                app.colour.pending.insert(surface.id(), None);
            }
            Request::Destroy => {
                // Back to untagged at its next commit, as unset.
                app.colour.taken.remove(&surface.id());
                app.colour.pending.insert(surface.id(), None);
            }
            _ => {}
        }
    }

    fn destroyed(app: &mut App, _: smithay::reexports::wayland_server::backend::ClientId, _: &WpColorManagementSurfaceV1, surface: &WlSurface) {
        if !surface.is_alive() {
            app.colour.forget(&surface.id());
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, WlSurface> for App {
    fn request(
        app: &mut App,
        _: &Client,
        object: &WpColorManagementSurfaceFeedbackV1,
        request: wp_color_management_surface_feedback_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        data: &mut DataInit<'_, App>,
    ) {
        use wp_color_management_surface_feedback_v1::{Error, Request};
        match request {
            Request::GetPreferred { image_description } | Request::GetPreferredParametric { image_description } => {
                if !surface.is_alive() {
                    object.post_error(Error::Inert, "the surface is gone");
                    return;
                }
                let d = app.screen_description(app.head_of_surface(surface));
                describe(data, image_description, Some(d), true, "");
            }
            Request::Destroy => {}
            _ => {}
        }
    }

    /// Off the list at once: kept there, it kept its surface with it, and
    /// the last buffer and sync points of every Vulkan program closed.
    fn destroyed(app: &mut App, _: smithay::reexports::wayland_server::backend::ClientId, gone: &WpColorManagementSurfaceFeedbackV1, _: &WlSurface) {
        app.colour.feedbacks.retain(|(o, _)| o != gone);
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<Params>> for App {
    // A repeated parameter is the client's error, posted inside its arm:
    // never a match guard with the value taken in it.
    #[allow(clippy::collapsible_match)]
    fn request(
        _: &mut App,
        _: &Client,
        object: &WpImageDescriptionCreatorParamsV1,
        request: wp_image_description_creator_params_v1::Request,
        params: &Mutex<Params>,
        _: &DisplayHandle,
        data: &mut DataInit<'_, App>,
    ) {
        use wp_image_description_creator_params_v1::{Error, Request};
        let mut p = params.lock().unwrap();
        let already = |object: &WpImageDescriptionCreatorParamsV1| object.post_error(Error::AlreadySet, "already set");
        match request {
            Request::SetTfNamed { tf } => {
                if p.tf.is_some() {
                    return already(object);
                }
                match tf.into_result().ok().and_then(Tf::named) {
                    Some(t) => p.tf = Some(t),
                    None => object.post_error(Error::InvalidTf, "a curve Stroma does not decode"),
                }
            }
            Request::SetTfPower { .. } => object.post_error(Error::UnsupportedFeature, "power curves are not supported"),
            Request::SetPrimariesNamed { primaries } => {
                if p.primaries.is_some() {
                    return already(object);
                }
                match primaries.into_result().ok().and_then(|n| Some((named_primaries(n)?, Some(n)))) {
                    Some(v) => p.primaries = Some(v),
                    None => object.post_error(Error::InvalidPrimariesNamed, "unknown primaries"),
                }
            }
            Request::SetPrimaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => {
                if p.primaries.is_some() {
                    return already(object);
                }
                let c = |v: i32| v as f32 / 1_000_000.0;
                p.primaries = Some(([[c(r_x), c(r_y)], [c(g_x), c(g_y)], [c(b_x), c(b_y)], [c(w_x), c(w_y)]], None));
            }
            Request::SetLuminances { min_lum, max_lum, reference_lum } => {
                if p.luminances.is_some() {
                    return already(object);
                }
                let min = min_lum as f32 / 10_000.0;
                if max_lum as f32 <= min || reference_lum as f32 <= min {
                    return object.post_error(Error::InvalidLuminance, "maximum or reference not above minimum");
                }
                p.luminances = Some([min, max_lum as f32, reference_lum as f32]);
            }
            Request::SetMasteringDisplayPrimaries { .. } => {
                if std::mem::replace(&mut p.mastering, true) {
                    already(object);
                }
            }
            Request::SetMasteringLuminance { min_lum, max_lum } => {
                if std::mem::replace(&mut p.mastering_luminance, true) {
                    return already(object);
                }
                if (max_lum as f32) <= min_lum as f32 / 10_000.0 {
                    object.post_error(Error::InvalidLuminance, "mastering maximum not above minimum");
                }
            }
            Request::SetMaxCll { max_cll } => {
                if p.max_cll.replace(max_cll as f32).is_some() {
                    already(object);
                }
            }
            Request::SetMaxFall { max_fall } => {
                if p.max_fall.replace(max_fall as f32).is_some() {
                    already(object);
                }
            }
            Request::Create { image_description } => {
                let (Some(tf), Some((primaries, named))) = (p.tf, p.primaries) else {
                    return object.post_error(Error::IncompleteSet, "a curve and primaries are needed");
                };
                if let (Some(cll), Some(fall)) = (p.max_cll, p.max_fall)
                    && fall > cll
                {
                    return object.post_error(Error::InvalidLuminance, "max_fall above max_cll");
                }
                let luminances = p.luminances.unwrap_or(match tf {
                    Tf::Pq => [0.005, 10_000.0, 203.0],
                    _ => [0.2, 80.0, 80.0],
                });
                let unit = match tf {
                    // PQ's maximum is its minimum plus 10 000, whatever was set.
                    Tf::Pq => 10_000.0,
                    // Every other curve's 1 at its maximum: 80 cd/m² unless
                    // set (scRGB's own is `create_windows_scrgb`).
                    _ => luminances[1],
                };
                let luminances = if tf == Tf::Pq { [luminances[0], luminances[0] + 10_000.0, luminances[2]] } else { luminances };
                let d = Description { tf, primaries, named, luminances, unit, target: None, max_cll: p.max_cll, max_fall: p.max_fall };
                describe(data, image_description, Some(d), false, "");
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Described> for App {
    fn request(app: &mut App, _: &Client, object: &WpImageDescriptionV1, request: wp_image_description_v1::Request, d: &Described, _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        use wp_image_description_v1::{Error, Request};
        if let Request::GetInformation { information } = request {
            let Some(desc) = d.desc else {
                return object.post_error(Error::NotReady, "the image description failed");
            };
            if !d.info {
                return object.post_error(Error::NoInformation, "a client's own description");
            }
            let info = data.init(information, ());
            // Told after this request is done with: `done` destroys the
            // info object, and sent inside the request that creates it, it
            // is gone before wayland-server hands it its data, which panics
            // (wayland-backend's common_poll.rs). A terminal asking what the
            // screen is killed the session that way (Akusen, 2026-12-09).
            app.server.events.insert_idle(move |_| inform(&info, &desc));
        }
    }
}

/// A description told, field by field, then `done` (which destroys `info`).
fn inform(info: &WpImageDescriptionInfoV1, desc: &Description) {
    if !info.is_alive() {
        return;
    }
    let c = |v: f32| (v * 1_000_000.0).round() as i32;
    let [r, g, b, w] = desc.primaries;
    info.primaries(c(r[0]), c(r[1]), c(g[0]), c(g[1]), c(b[0]), c(b[1]), c(w[0]), c(w[1]));
    if let Some(n) = desc.named {
        info.primaries_named(n);
    }
    info.tf_named(desc.tf.name());
    let [min, max, reference] = desc.luminances;
    info.luminances((min * 10_000.0).round() as u32, max.round() as u32, reference.round() as u32);
    let (tp, [tmin, tmax]) = desc.target.unwrap_or((desc.primaries, [min, max]));
    let [r, g, b, w] = tp;
    info.target_primaries(c(r[0]), c(r[1]), c(g[0]), c(g[1]), c(b[0]), c(b[1]), c(w[0]), c(w[1]));
    info.target_luminance((tmin * 10_000.0).round() as u32, tmax.round() as u32);
    info.done();
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for App {
    fn request(_: &mut App, _: &Client, _: &WpImageDescriptionInfoV1, _: <WpImageDescriptionInfoV1 as Resource>::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BT.2020 to BT.709 is BT.2087's inverse, white stays white.
    #[test]
    fn bt2020_goes_to_bt709_as_bt2087_says() {
        let m = to_bt709(&BT2020);
        let want = [[1.6605, -0.5876, -0.0728], [-0.1246, 1.1329, -0.0083], [-0.0182, -0.1006, 1.1187]];
        for i in 0..3 {
            for j in 0..3 {
                assert!((m[i][j] - want[i][j]).abs() < 2e-3, "{m:?}");
            }
            assert!((m[i].iter().sum::<f32>() - 1.0).abs() < 1e-4);
        }
        let id = to_bt709(&SRGB);
        assert!((id[0][0] - 1.0).abs() < 1e-5 && id[0][1].abs() < 1e-5);
    }

    /// An SDR screen tells its panel as its target, within SDR's range, and
    /// is still decoded as nothing.
    #[test]
    fn an_sdr_screen_tells_its_panel_as_target() {
        let p3 = [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]];
        let d = Description::sdr_on(Some(p3));
        assert_eq!(d.target, Some((p3, [0.2, 80.0])));
        assert_eq!(d.primaries, SRGB);
        assert_eq!(d.for_genoma(), None);
        assert_eq!(Description::sdr_on(None), Description::SDR);
    }

    /// Untagged-looking SDR needs no decoding; PQ is scaled so its
    /// reference white lands on SDR white.
    #[test]
    fn only_what_is_not_sdr_is_decoded() {
        assert_eq!(Description::SDR.for_genoma(), None);
        let pq = Description { tf: Tf::Pq, primaries: BT2020, named: Some(Primaries::Bt2020), luminances: [0.005, 10_000.0, 203.0], unit: 10_000.0, target: None, max_cll: None, max_fall: None };
        let c = pq.for_genoma().expect("decoded");
        assert!((c.scale - 10_000.0 / 203.0).abs() < 1e-3);
    }
}
