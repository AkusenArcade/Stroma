//! Direct scanout: a head whose frame is nothing but one client's buffer
//! (a fullscreen game, a video) shows that buffer straight, as the display
//! engine reads it, instead of Stroma drawing it again. Less work for the
//! GPU, a frame sooner, and an HDR game's pixels as it made them.
//!
//! Whether it can is read off the frame Stroma composed: one opaque
//! picture covering the whole screen at its pixels, with nothing over it
//! (the cursor when it is drawn, Bioma's overlay, a dialog, the gamma
//! ramps all are), a client's dmabuf, in the screen's own colour (SDR on
//! an SDR screen; PQ over BT.2020 with the screen's SDR white as reference
//! on an HDR one). Anything else, and the frame is drawn as always. The
//! screen's ICC profile, a matrix and curves, is applied by the display
//! engine on the way (crate::backend::pipeline).

use genoma_render::{DrawList, Image, Rect};

use crate::App;
use crate::colour::{BT2020, SRGB, Tf};

/// The picture alone making every pixel of a frame `size` pixels large.
/// The list's layers are read from the top: one that paints nothing on
/// the screen (the cursor of a pointer on another head, a window scrolled
/// away beside, its rim and shadow) is passed; the first that does must
/// have no shader on the screen, nor particle, text or path, and its last
/// image on the screen must be
/// opaque, cover the frame exactly and be drawn as it is (its rects lie
/// under its images).
pub fn sole_picture(list: &DrawList, size: (u32, u32)) -> Result<&Image, &'static str> {
    if list.turn != 0 {
        return Err("the screen is turned");
    }
    if list.part.is_some() {
        return Err("the screen is zoomed");
    }
    if list.recolour.is_some() {
        return Err("the screen's colours are filtered");
    }
    let (w, h) = (size.0 as f32, size.1 as f32);
    let on_screen = |origin: [f32; 2], extent: [f32; 2], clip: [f32; 4], transform: &[[f32; 4]; 4]| {
        if *transform != Rect::IDENTITY {
            return true;
        }
        let x0 = origin[0].max(clip[0]).max(0.0);
        let y0 = origin[1].max(clip[1]).max(0.0);
        let x1 = (origin[0] + extent[0]).min(clip[2]).min(w);
        let y1 = (origin[1] + extent[1]).min(clip[3]).min(h);
        x0 < x1 && y0 < y1
    };
    // Each layer's end, counted by kind, the last's the list's own.
    let mut ends: Vec<genoma_render::Layer> = list.breaks.clone();
    ends.push(genoma_render::Layer {
        rects: list.rects.len(),
        paths: list.paths.len(),
        images: list.images.len(),
        shaders: list.shaders.len(),
        emitters: list.emitters.len(),
        texts: list.texts.len(),
    });
    for n in (0..ends.len()).rev() {
        let end = &ends[n];
        let zero = genoma_render::Layer { rects: 0, paths: 0, images: 0, shaders: 0, emitters: 0, texts: 0 };
        let begin = if n == 0 { &zero } else { &ends[n - 1] };
        // Shaders (a window's rim, a shadow) where they land; particles,
        // texts and paths are taken as over it wherever they are.
        let shaded = list.shaders[begin.shaders..end.shaders].iter().any(|s| on_screen(s.origin, [s.size[0] * s.scale, s.size[1] * s.scale], s.clip, &s.transform));
        if shaded || end.emitters > begin.emitters || end.texts > begin.texts || end.paths > begin.paths {
            return Err("something drawn over it");
        }
        let shown = list.images[begin.images..end.images].iter().rev().find(|i| on_screen(i.origin, i.size, i.clip, &i.transform));
        let Some(i) = shown else {
            if list.rects[begin.rects..end.rects].iter().any(|r| on_screen(r.origin, r.size, r.clip, &r.transform)) {
                return Err("something drawn over it");
            }
            continue;
        };
        if i.origin != [0.0, 0.0] || i.size != [w, h] || i.uv != [0.0, 0.0, 1.0, 1.0] {
            return Err("the picture on top does not cover the screen");
        }
        if i.clip[0] > 0.0 || i.clip[1] > 0.0 || i.clip[2] < w || i.clip[3] < h {
            return Err("the picture on top is cut");
        }
        if i.radius != 0.0 {
            return Err("the picture on top has round corners");
        }
        if i.alpha < 1.0 {
            return Err("the picture on top is see-through");
        }
        // A fade's span (its second) of zero is none.
        if i.transform != Rect::IDENTITY || i.mask.is_some() || i.fade[1] != 0.0 {
            return Err("the picture on top is bent, masked or faded");
        }
        if i.filter != Image::NO_FILTER {
            return Err("the picture on top is filtered");
        }
        if i.blend != Image::OPAQUE {
            return Err("the picture on top is not opaque");
        }
        return Ok(i);
    }
    Err("no picture on top")
}

impl App {
    /// A head's frame shown straight from the one client's buffer it is
    /// (direct scanout), when it can be: true when it was, and the frame
    /// need not be drawn. Why not, or "direct", kept for `monitors`.
    pub fn scan_out(&mut self, head: usize, list: &DrawList) -> bool {
        self.heads[head].torn = false;
        let tried = self.try_scan_out(head, list);
        let said = match &tried {
            Ok(true) => "direct".to_owned(),
            Ok(false) => "direct, were it a monitor".to_owned(),
            Err(why) => why.clone(),
        };
        let h = &mut self.heads[head];
        if h.scanout.as_deref() != Some(said.as_str()) {
            if self.fullscreen_on(head) {
                log::debug!("{}: scanout {said}", self.heads[head].name);
            }
            self.heads[head].scanout = Some(said);
        }
        matches!(tried, Ok(true))
    }

    /// Ok(true): shown straight. Ok(false): it could be, but the backend
    /// is not a terminal's (headless, nested), which draws as always.
    fn try_scan_out(&mut self, head: usize, list: &DrawList) -> Result<bool, String> {
        let name = self.heads[head].name.clone();
        let asked = self.config.config().monitors.iter().find(|m| m.name == name).and_then(|m| m.direct_scanout);
        if asked == Some(false) {
            return Err("off in its config".into());
        }
        if !self.fullscreen_on(head) {
            return Err("no window fullscreen".into());
        }
        let picture = sole_picture(list, self.heads[head].mode)?;
        let (surface, buffer, import) = self.surfaces.scanout_buffer(picture.key)?;
        // Its colour as the screen's: nothing to convert.
        let described = self.colour.current.get(&surface);
        match self.backend.hdr_of(&name) {
            None => {
                // A profile of a matrix and curves is the plane's to apply
                // (crate::backend::pipeline), where it can.
                if matches!(&self.heads[head].icc.read, Some(Ok(p)) if p.stages().is_none()) {
                    return Err("the screen has an ICC profile made of tables".into());
                }
                if described.is_some_and(|d| !matches!(d.tf, Tf::Srgb | Tf::Gamma22) || d.primaries != SRGB) {
                    return Err("its colour is not the screen's (SDR)".into());
                }
            }
            Some((white, _)) => {
                let Some(d) = described.filter(|d| d.tf == Tf::Pq && d.primaries == BT2020) else {
                    return Err("its colour is not the screen's (PQ over BT.2020)".into());
                };
                if (d.luminances[2] - white).abs() > 0.5 {
                    return Err(format!("its reference white {} is not the screen's SDR white {white}", d.luminances[2]));
                }
            }
        }
        use smithay::backend::allocator::Buffer as _;
        let (w, h) = self.heads[head].mode;
        if buffer.size() != (w as i32, h as i32).into() {
            return Err("its buffer is not the screen's size".into());
        }
        let tear = self.tears(head);
        let crate::backend::Backend::Tty(t) = &mut self.backend else { return Ok(false) };
        t.may_scan_out(&name)?;
        self.heads[head].torn = t.scan_out(&name, &buffer, import, tear)?;
        self.surfaces.hold_on_screen(import);
        Ok(true)
    }

    /// Clients' buffers a monitor showed straight and no longer does:
    /// given back to their clients (crate::surfaces).
    pub fn give_back_off_screen(&mut self) {
        let crate::backend::Backend::Tty(t) = &mut self.backend else { return };
        for import in t.take_off_screen() {
            self.surfaces.off_screen(&self.renderer, import);
        }
    }
}
