//! A room's strip moved by the fingers: the way from one column to the
//! next is one step, however wide the column (Akusen, round 4: the travel
//! of a gesture is never in proportion to what it moves). The stops of the
//! strip are worked out when the fingers land; between two of them the
//! strip stands in proportion, and past the last it gives a little.

use crate::{Layout, MonitorId, Rect, RoomId, Space, WindowId};

/// How far past its ends a strip, or a line of rooms, gives: a share of a
/// step, however far the fingers go on.
const GIVE: f64 = 0.15;

/// A place the strip comes to rest at: how far scrolled, and the column
/// that has the focus there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub scroll: f64,
    pub column: usize,
}

/// A strip under the fingers.
#[derive(Clone, Debug)]
pub struct Slide {
    room: RoomId,
    zone: usize,
    stops: Vec<Stop>,
    /// The stop it was at when the fingers landed.
    at: usize,
    /// How far it was scrolled then (a centred column is at no stop).
    from: f64,
    /// In dwindle there is no strip: each step focuses the window beside,
    /// and these many steps have been taken.
    stepped: Option<i32>,
}

/// `p` kept between `lo` and `hi`, giving a little past them.
pub fn give(p: f64, lo: f64, hi: f64) -> f64 {
    let past = |d: f64| GIVE * d / (d + 1.0);
    if p < lo {
        lo - past(lo - p)
    } else if p > hi {
        hi + past(p - hi)
    } else {
        p
    }
}

impl Space {
    /// The strip of a monitor's shown room (of the scratchpad shown over
    /// it, if one is) as the fingers find it; None with nothing to move.
    pub fn slide_begin(&self, monitor: MonitorId) -> Option<Slide> {
        let room = match self.pad() {
            Some(pad) if self.pads.on == Some(monitor) => pad,
            _ => self.active_room(monitor)?,
        };
        let zone = self.rooms.get(&room)?.focused_zone;
        let z = &self.rooms[&room].zones[zone];
        if z.strip.is_empty() {
            return None;
        }
        if z.layout == Layout::Dwindle {
            return Some(Slide { room, zone, stops: Vec::new(), at: 0, from: 0.0, stepped: Some(0) });
        }
        let length = self.zone_length(room, zone)?;
        let z = &self.rooms[&room].zones[zone];
        let (stops, at) = z.strip.stops(length, self.settings.gap);
        Some(Slide { room, zone, stops, at, from: z.strip.scrolled(), stepped: None })
    }

    /// The strip `p` steps on from where the fingers found it (negative:
    /// back). Whether the focus moved with it (dwindle).
    pub fn slide_to(&mut self, slide: &mut Slide, p: f64) -> bool {
        if let Some(taken) = slide.stepped {
            let to = p.round() as i32;
            if to == taken {
                return false;
            }
            slide.stepped = Some(to);
            if let Some(w) = self.room_focus(slide.room) {
                self.focus(w);
            }
            for _ in 0..(to - taken).abs() {
                self.focus_column((to - taken).signum() as isize);
            }
            return true;
        }
        let scroll = slide.scroll_at(p);
        if let Some(r) = self.rooms.get_mut(&slide.room)
            && let Some(z) = r.zones.get_mut(slide.zone)
        {
            z.strip.set_scroll(scroll);
        }
        false
    }

    /// The fingers lifted: the strip comes to rest `steps` from where they
    /// found it, the column it stops at focused. The window that is.
    pub fn slide_end(&mut self, slide: &Slide, steps: i32) -> Option<WindowId> {
        if slide.stepped.is_some() {
            return self.room_focus(slide.room);
        }
        let z = self.rooms.get_mut(&slide.room)?.zones.get_mut(slide.zone)?;
        if steps == 0 {
            z.strip.set_scroll(slide.from);
            return None;
        }
        let stop = *slide.stops.get(slide.index(steps))?;
        z.strip.set_scroll(stop.scroll);
        let w = z.strip.focus_at(stop.column)?;
        self.focus(w);
        Some(w)
    }

    /// The room a slide is of.
    pub fn slide_room(&self, slide: &Slide) -> RoomId {
        slide.room
    }

    /// The zone's length along its axis, on the monitor its room is on (a
    /// scratchpad's on its plate).
    fn zone_length(&self, room: RoomId, zone: usize) -> Option<f64> {
        let pad = self.pad_monitor().filter(|_| self.is_pad(room)).and_then(|m| self.pad_area(m, true));
        let size = match pad {
            Some(a) => Rect::new(0.0, 0.0, a.w, a.h),
            None => self.room_home(room).map(|(m, _)| self.monitors[m].usable)?,
        };
        let z = self.rooms.get(&room)?.zones.get(zone)?;
        Some(z.axis.along(Rect::new(0.0, 0.0, size.w * z.share, size.h)).0)
    }
}

impl Slide {
    fn index(&self, steps: i32) -> usize {
        (self.at as i64 + i64::from(steps)).clamp(0, self.stops.len() as i64 - 1) as usize
    }

    /// The steps it may go back and on.
    pub fn reach(&self) -> (i32, i32) {
        if self.stepped.is_some() {
            return (i32::MIN / 2, i32::MAX / 2);
        }
        (-(self.at as i32), self.stops.len() as i32 - 1 - self.at as i32)
    }

    /// How far the strip is scrolled `p` steps on.
    fn scroll_at(&self, p: f64) -> f64 {
        let (lo, hi) = self.reach();
        let (lo, hi) = (f64::from(lo), f64::from(hi));
        // Where it was found stands for the stop it was at.
        let of = |i: i64| if i == 0 { self.from } else { self.stops[self.index(i as i32)].scroll };
        let (a, b) = if p < lo {
            (p - lo, lo)
        } else if p > hi {
            (p - hi, hi)
        } else {
            let i = p.floor();
            let k = p - i;
            let (s, t) = (of(i as i64), of((i + 1.0).min(hi) as i64));
            return s + (t - s) * k;
        };
        // Past an end: it gives, a share of the screen at most.
        of(b as i64) + (give(a, 0.0, 0.0)) * PAST
    }
}

/// What a whole step past an end would be, logical units.
const PAST: f64 = 400.0;

#[cfg(test)]
mod tests {
    use crate::{Axis, Settings, Size, Space};

    fn space(n: u64) -> (Space, crate::MonitorId) {
        let mut s = Space::new(Settings { gap: 10.0, ..Settings::default() });
        let m = s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Horizontal);
        for w in 1..=n {
            s.open(w);
        }
        (s, m)
    }

    fn left_of(s: &Space, w: u64) -> f64 {
        s.arrange().into_iter().find(|p| p.window == w).unwrap().rect.x
    }

    #[test]
    fn a_step_brings_the_next_column_and_focuses_it() {
        let (mut s, m) = space(4);
        s.focus(1);
        let mut slide = s.slide_begin(m).unwrap();
        // Two halves in view, two past the edge: two steps on, none back.
        assert_eq!(slide.reach(), (0, 2));
        let start = left_of(&s, 3);
        s.slide_to(&mut slide, 0.5);
        let half = left_of(&s, 3);
        s.slide_to(&mut slide, 1.0);
        let whole = left_of(&s, 3);
        assert!((half - (start + whole) / 2.0).abs() < 1e-6, "in proportion: {start} {half} {whole}");
        assert_eq!(s.focused(), Some(1), "the focus waits for the fingers to lift");
        assert_eq!(s.slide_end(&slide, 1), Some(3));
        assert_eq!(s.focused(), Some(3));
        assert!((left_of(&s, 3) - whole).abs() < 1e-6, "where the fingers left it");
    }

    #[test]
    fn a_step_is_a_column_however_wide() {
        for width in [0.25, 0.5, 1.0] {
            let (mut s, m) = space(8);
            for w in 1..=8 {
                s.set_window_width(w, width);
            }
            s.focus(1);
            let slide = s.slide_begin(m).unwrap();
            s.slide_end(&slide, 1);
            let seen = (1.0f64 / width).round() as u64;
            assert_eq!(s.focused(), Some(seen + 1), "the column brought into view, {width} wide");
        }
    }

    #[test]
    fn all_in_view_a_step_is_the_column_beside() {
        let (mut s, m) = space(2);
        s.focus(1);
        let slide = s.slide_begin(m).unwrap();
        assert_eq!(slide.reach(), (0, 1));
        s.slide_end(&slide, 1);
        assert_eq!(s.focused(), Some(2));
        assert_eq!(left_of(&s, 1), 10.0, "nothing scrolled");
    }

    #[test]
    fn let_go_where_it_began_nothing_changes() {
        let (mut s, m) = space(4);
        s.focus(2);
        s.center_column();
        let before = left_of(&s, 2);
        let mut slide = s.slide_begin(m).unwrap();
        s.slide_to(&mut slide, 0.4);
        assert_ne!(left_of(&s, 2), before);
        assert_eq!(s.slide_end(&slide, 0), None);
        assert_eq!((left_of(&s, 2), s.focused()), (before, Some(2)));
    }

    #[test]
    fn past_its_end_it_gives_a_little() {
        let (mut s, m) = space(3);
        let mut slide = s.slide_begin(m).unwrap();
        let end = left_of(&s, 3);
        s.slide_to(&mut slide, 5.0);
        let past = end - left_of(&s, 3);
        assert!(past > 1.0 && past < 100.0, "{past}");
        s.slide_to(&mut slide, 50.0);
        assert!(end - left_of(&s, 3) < 100.0, "however far the fingers go");
    }

    #[test]
    fn back_and_on_again_it_is_where_it_was() {
        let (mut s, m) = space(5);
        s.focus(5);
        let before = left_of(&s, 5);
        let slide = s.slide_begin(m).unwrap();
        assert_eq!(slide.reach(), (-3, 0));
        s.slide_end(&slide, -1);
        assert_eq!(s.focused(), Some(3));
        let slide = s.slide_begin(m).unwrap();
        s.slide_end(&slide, 1);
        assert_eq!((s.focused(), left_of(&s, 5)), (Some(5), before));
    }

    #[test]
    fn in_dwindle_a_step_is_the_window_beside() {
        let (mut s, m) = space(2);
        s.set_monitor_layout(m, crate::Layout::Dwindle);
        s.focus(1);
        let mut slide = s.slide_begin(m).unwrap();
        assert!(!s.slide_to(&mut slide, 0.3));
        assert!(s.slide_to(&mut slide, 0.9));
        assert_eq!(s.focused(), Some(2));
    }
}
