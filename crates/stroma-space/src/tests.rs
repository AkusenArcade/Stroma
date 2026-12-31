use super::*;

const WIDE: Size = Size { w: 3440.0, h: 1440.0 };
const SMALL: Size = Size { w: 1920.0, h: 1080.0 };

fn space() -> (Space, MonitorId) {
    let mut s = Space::new(Settings::default());
    let m = s.add_monitor("DP-1", WIDE, Axis::Horizontal);
    (s, m)
}

fn order(s: &Space, room: RoomId) -> Vec<WindowId> {
    s.rooms[&room].windows().collect()
}

#[test]
fn every_line_ends_in_one_empty_room() {
    let (mut s, m) = space();
    assert_eq!(s.monitors()[0].rooms.len(), 1);
    s.open(1);
    assert_eq!(s.monitors()[0].rooms.len(), 2);
    s.close(1);
    // The active room, now empty, and the empty one after it: one goes.
    s.switch_room(m, 1);
    assert_eq!(s.monitors()[0].rooms.len(), 1);
}

#[test]
fn rooms_line_up_across_the_scrolling_axis() {
    let (mut s, m) = space();
    s.open(1);
    let line = s.monitors()[0].rooms.clone();
    let a = s.room_rect(line[0]).unwrap();
    let b = s.room_rect(line[1]).unwrap();
    // Scrolling sideways: rooms one under the other, as in niri.
    assert_eq!((a.x, b.x), (0.0, 0.0));
    assert!(b.y >= a.y + a.h);
    // Switching room moves the camera, nothing else.
    let before = s.camera(m).unwrap();
    s.switch_room(m, 1);
    assert_eq!(s.camera(m).unwrap().centre.y - before.centre.y, b.y - a.y);
}

#[test]
fn a_vertical_monitor_lines_its_rooms_sideways_beside_the_others() {
    let (mut s, _) = space();
    let v = s.add_monitor("HDMI-A-1", Size { w: 1080.0, h: 1920.0 }, Axis::Vertical);
    s.set_active_monitor(v);
    s.open(1);
    let line = s.monitors()[1].rooms.clone();
    let a = s.room_rect(line[0]).unwrap();
    let b = s.room_rect(line[1]).unwrap();
    assert!(a.x >= WIDE.w, "beside the first monitor's line");
    assert_eq!(a.y, b.y);
    assert!(b.x >= a.x + a.w);
}

#[test]
fn windows_are_placed_inside_their_room_on_the_plane() {
    let (mut s, m) = space();
    s.open(1);
    s.switch_room(m, 1);
    s.open(2);
    for p in s.arrange() {
        let room = s.room_rect(p.room).unwrap();
        assert!(p.rect.x >= room.x && p.rect.y >= room.y && p.rect.y + p.rect.h <= room.y + room.h, "{p:?} in {room:?}");
    }
    assert_ne!(s.room_of(1), s.room_of(2));
}

#[test]
fn a_moved_column_is_undone() {
    let (mut s, _) = space();
    for w in 1..=3 {
        s.open(w);
    }
    let room = s.room_of(1).unwrap();
    s.focus(1);
    s.move_column(1);
    assert_eq!(order(&s, room), [2, 1, 3]);
    assert!(s.undo());
    assert_eq!(order(&s, room), [1, 2, 3]);
}

#[test]
fn undo_passes_over_opening_and_closing() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    s.focus(1);
    s.move_column(1);
    s.open(3);
    s.close(3);
    let room = s.room_of(1).unwrap();
    // The move is what comes back; 3 stays closed, 1 and 2 stay open.
    assert!(s.undo());
    assert_eq!(order(&s, room), [1, 2]);
    assert!(!s.undo());
}

#[test]
fn the_selection_moves_together_and_comes_back_together() {
    let (mut s, _) = space();
    for w in 1..=3 {
        s.open(w);
    }
    let home = s.room_of(1).unwrap();
    s.select(1, true);
    s.select(3, true);
    s.send_to_room(1);
    let there = s.room_of(1).unwrap();
    assert_ne!(there, home);
    assert_eq!(s.room_of(3), Some(there));
    assert_eq!(s.room_of(2), Some(home));
    assert!(s.undo());
    assert_eq!(order(&s, home), [1, 2, 3]);
}

#[test]
fn without_a_selection_the_focused_window_is_the_target() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    assert_eq!(s.targets(), [2]);
    s.select(1, true);
    assert_eq!(s.targets(), [1]);
}

#[test]
fn a_monitor_unplugged_leaves_its_windows_on_another() {
    let (mut s, _) = space();
    let other = s.add_monitor("HDMI-A-1", SMALL, Axis::Horizontal);
    s.set_active_monitor(other);
    s.open(7);
    s.remove_monitor(other);
    assert!(s.room_of(7).is_some());
    assert_eq!(s.monitors().len(), 1);
    // Still ends in one empty room.
    let line = &s.monitors()[0].rooms;
    assert!(s.rooms[line.last().unwrap()].is_empty());
}

#[test]
fn the_window_at_a_point_is_found_on_the_plane() {
    let (mut s, _) = space();
    s.open(1);
    let p = s.arrange()[0].rect.centre();
    assert_eq!(s.window_at(p), Some(1));
    assert_eq!(s.window_at(Point { x: -10.0, y: -10.0 }), None);
}

#[test]
fn a_column_centred_sits_in_the_middle() {
    let (mut s, _) = space();
    s.open(1);
    s.center_column();
    let r = s.arrange()[0].rect;
    let room = s.room_rect(s.room_of(1).unwrap()).unwrap();
    assert!((r.centre().x - room.centre().x).abs() < 0.5, "{r:?} in {room:?}");
}

#[test]
fn a_room_shown_by_id_brings_its_focus_back() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_room(1);
    let (home, away) = (s.room_of(1).unwrap(), s.room_of(2).unwrap());
    assert_ne!(home, away);
    s.show_room(home);
    assert_eq!((s.active_room(m), s.focused()), (Some(home), Some(1)));
    s.show_room(away);
    assert_eq!((s.active_room(m), s.focused()), (Some(away), Some(2)));
    assert_eq!(s.monitors()[0].shown(), Some(away));
    assert_eq!(s.room_focus(home), Some(1));
}

#[test]
fn windows_keep_out_of_what_a_bar_keeps() {
    let (mut s, m) = space();
    s.open(1);
    let size = s.monitors()[0].size;
    s.set_monitor_usable(m, Rect::new(0.0, 40.0, size.w, size.h - 40.0));
    let r = s.arrange()[0].rect;
    let room = s.room_rect(s.room_of(1).unwrap()).unwrap();
    assert_eq!(r.y - room.y, 40.0 + s.settings.gap);
    assert_eq!(r.h, size.h - 40.0 - 2.0 * s.settings.gap);
}

#[test]
fn a_floating_window_sits_over_the_tiles_and_is_found_first() {
    let (mut s, _) = space();
    s.open(1);
    s.open_floating(2, Size { w: 400.0, h: 300.0 });
    assert!(s.is_floating(2) && !s.is_floating(1));
    assert_eq!(s.focused(), Some(2));
    let f = s.arrange().into_iter().find(|p| p.window == 2).unwrap();
    assert!(f.floating);
    let room = s.room_rect(s.room_of(2).unwrap()).unwrap();
    assert!((f.rect.centre().x - room.centre().x).abs() < 1.0, "centred: {:?}", f.rect);
    assert_eq!(s.window_at(f.rect.centre()), Some(2), "over the tile under it");
    s.move_floating(2, Point { x: 10.0, y: 5.0 });
    let g = s.arrange().into_iter().find(|p| p.window == 2).unwrap().rect;
    assert_eq!((g.x - f.rect.x, g.y - f.rect.y), (10.0, 5.0));
    // Closed, the focus goes back to the tile.
    s.close(2);
    assert_eq!(s.focused(), Some(1));
}

#[test]
fn floating_toggles_and_travels() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    s.toggle_floating(2, Size { w: 300.0, h: 200.0 });
    assert!(s.is_floating(2));
    assert_eq!(s.room_focus(s.room_of(2).unwrap()), Some(2));
    let home = s.room_of(2).unwrap();
    s.send_to_room(1);
    assert!(s.is_floating(2), "still floating where it went");
    assert_ne!(s.room_of(2), Some(home));
    s.toggle_floating(2, Size { w: 300.0, h: 200.0 });
    assert!(!s.is_floating(2) && s.place(2).is_some());
}

#[test]
fn declared_rooms_head_the_line_and_stay_empty() {
    let (mut s, m) = space();
    s.open(1);
    let web = s.declare_room(m, "web").unwrap();
    let chat = s.declare_room(m, "chat").unwrap();
    assert_eq!(s.declare_room(m, "web"), Some(web), "the same room again");
    let line = s.monitors()[0].rooms().to_vec();
    assert_eq!(&line[..2], &[web, chat]);
    assert_eq!(s.active_room(m), s.room_of(1), "the shown room stays shown");
    s.open_in(2, web);
    s.send_to_room(1);
    assert!(s.monitors()[0].rooms().contains(&web), "kept when emptied");
    assert_eq!(s.room_named("chat"), Some(chat));
}

#[test]
fn a_new_monitor_shows_its_first_declared_room() {
    let (mut s, m) = space();
    let web = s.declare_room(m, "web").unwrap();
    s.declare_room(m, "chat").unwrap();
    assert_ne!(s.active_room(m), Some(web), "declared below the empty room shown");
    s.show_first_room(m);
    assert_eq!(s.active_room(m), Some(web), "the topmost room shown");
    // A room with windows that is shown stays shown.
    let (mut s, m) = space();
    s.open(1);
    let busy = s.room_of(1);
    s.declare_room(m, "web").unwrap();
    s.show_first_room(m);
    assert_eq!(s.active_room(m), busy, "a room with windows stays");
}

fn rect_of(s: &Space, w: WindowId) -> Rect {
    s.arrange().into_iter().find(|p| p.window == w).unwrap().rect
}

#[test]
fn a_window_joins_the_column_beside_it_and_leaves_it_again() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    s.open(3);
    s.focus(2);
    s.join_column(-1);
    let (a, b) = (rect_of(&s, 1), rect_of(&s, 2));
    assert_eq!(a.x, b.x, "one column");
    assert!(b.y > a.y, "stacked below");
    assert_eq!(s.focused(), Some(2));
    // Up and down move the focus inside the column, and the window too.
    s.focus_row(-1);
    assert_eq!(s.focused(), Some(1));
    s.move_row(1);
    assert!(rect_of(&s, 1).y > rect_of(&s, 2).y);
    // Out to the right: a column of its own again, between 2's and 3's.
    s.leave_column(1);
    let (a, b, c) = (rect_of(&s, 2), rect_of(&s, 1), rect_of(&s, 3));
    assert!(a.x < b.x && b.x < c.x, "{a:?} {b:?} {c:?}");
    assert_eq!(s.focused(), Some(1));
}

#[test]
fn joining_and_leaving_are_undone() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    let room = s.room_of(1).unwrap();
    s.join_column(-1);
    assert_eq!(rect_of(&s, 1).x, rect_of(&s, 2).x);
    assert!(s.undo());
    assert_eq!(order(&s, room), [1, 2]);
    assert!(rect_of(&s, 2).x > rect_of(&s, 1).x);
}

#[test]
fn a_window_alone_does_not_leave_its_column_nor_join_past_the_end() {
    let (mut s, _) = space();
    s.open(1);
    let before = s.log().len();
    s.leave_column(1);
    s.join_column(-1);
    s.join_column(1);
    assert_eq!(s.log().len(), before);
}

#[test]
fn a_maximized_column_fills_the_room_and_goes_back() {
    let (mut s, m) = space();
    s.open(1);
    let half = rect_of(&s, 1).w;
    s.toggle_maximized();
    let usable = s.monitors().iter().find(|x| x.id == m).unwrap().usable;
    let full = rect_of(&s, 1);
    assert!(full.w > half * 1.9 && full.w < usable.w, "{full:?}");
    s.toggle_maximized();
    assert_eq!(rect_of(&s, 1).w, half);
    // Undone, it is maximized again, then as it was.
    s.toggle_maximized();
    s.toggle_maximized();
    assert!(s.undo());
    assert_eq!(rect_of(&s, 1).w, full.w);
}

#[test]
fn widths_cycle_and_step() {
    let (mut s, _) = space();
    s.open(1);
    let widths = [0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0];
    let share = |s: &Space| {
        let p = s.place(1).unwrap();
        s.rooms[&p.room].zones[p.zone].strip.width_of(1).unwrap()
    };
    s.cycle_width(&widths);
    assert!((share(&s) - 2.0 / 3.0).abs() < 1e-9);
    s.cycle_width(&widths);
    assert!((share(&s) - 0.25).abs() < 1e-9, "after the widest, the narrowest");
    s.resize_column(-0.5);
    assert!((share(&s) - scrolling::MIN_WIDTH).abs() < 1e-9, "never narrower than a tenth");
    s.resize_column(0.1);
    assert!((share(&s) - 0.2).abs() < 1e-9);
    assert!(s.undo());
    assert!((share(&s) - scrolling::MIN_WIDTH).abs() < 1e-9);
}

#[test]
fn rooms_are_reached_by_their_number() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.take_to_room(1);
    let line = s.monitors()[0].rooms.clone();
    assert_eq!((s.room_of(1), s.room_of(2)), (Some(line[0]), Some(line[1])));
    assert_eq!(s.focused(), Some(2), "the focus goes with it");
    s.go_to_room(m, 0);
    assert_eq!((s.active_room(m), s.focused()), (Some(line[0]), Some(1)));
    // Past the end: the empty room that ends the line.
    s.go_to_room(m, 8);
    assert_eq!(s.active_room(m), Some(line[2]));
    assert_eq!(s.focused(), None);
}

#[test]
fn a_window_is_sent_to_another_monitors_room() {
    let (mut s, _) = space();
    let other = s.add_monitor("HDMI-A-1", SMALL, Axis::Horizontal);
    s.open(1);
    let there = s.active_room(other).unwrap();
    s.send_to(there);
    assert_eq!(s.room_of(1), Some(there));
    assert_eq!(s.focused(), Some(1));
}

fn placed(s: &Space, w: WindowId) -> Placed {
    s.arrange().into_iter().find(|p| p.window == w).unwrap()
}

#[test]
fn a_window_sent_to_the_scratchpad_waits_past_the_left_edge() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    assert!(s.in_pad(2));
    assert_eq!(s.focused(), Some(1), "the room's window has the focus again");
    let p = placed(&s, 2);
    assert!(p.over && p.rect.x + p.rect.w < 0.0, "hidden past the left edge: {:?}", p.rect);
    // Shown: over the left half of the room, focused; the room unmoved.
    let before = placed(&s, 1).rect;
    s.toggle_pad(m);
    let p = placed(&s, 2);
    assert!(p.rect.x > 0.0 && p.rect.x + p.rect.w <= WIDE.w / 2.0, "{:?}", p.rect);
    assert_eq!(s.focused(), Some(2));
    assert_eq!(placed(&s, 1).rect, before, "never pushing the room");
    assert_eq!(s.window_at(Point { x: p.rect.x + 10.0, y: p.rect.y + 10.0 }), Some(2), "over the room's windows");
    // Hidden again: the focus back where it was.
    s.toggle_pad(m);
    assert_eq!(s.focused(), Some(1));
    // Sent back from the scratchpad, to the room shown.
    s.toggle_pad(m);
    s.send_to_pad();
    assert!(!s.in_pad(2));
    assert_eq!(s.room_of(2), s.active_room(m));
}

/// A floating window on a scratchpad is laid out on it: over its windows,
/// within it, hidden with it; sent back, in the middle of the room.
#[test]
fn a_floating_window_stands_on_its_scratchpad() {
    let (mut s, m) = space();
    s.open(1);
    s.toggle_pad(m);
    s.send_to_pad();
    let pad = s.pad().unwrap();
    s.open_floating_in(2, pad, Size { w: 600.0, h: 400.0 });
    let area = s.pad_area(m, true).unwrap();
    let p = placed(&s, 2);
    assert!(p.over && p.floating, "{p:?}");
    assert!((p.rect.x + p.rect.w / 2.0 - area.x - area.w / 2.0).abs() <= 1.0, "in its middle: {:?} of {area:?}", p.rect);
    assert_eq!(s.window_at(Point { x: p.rect.x + 5.0, y: p.rect.y + 5.0 }), Some(2), "over the scratchpad's windows");
    let fit = s.fit_floating(2, Size { w: 9000.0, h: 9000.0 });
    assert!(fit.w < area.w && fit.h < area.h, "no larger than it: {fit:?}");
    s.toggle_pad(m);
    assert!(placed(&s, 2).rect.x + 600.0 < 0.0, "hidden with it");
    s.toggle_pad(m);
    s.focus(2);
    s.send_to_pad();
    assert!(!s.in_pad(2));
    let p = placed(&s, 2);
    assert!(!p.over && (p.rect.x + p.rect.w / 2.0 - WIDE.w / 2.0).abs() <= 1.0, "in the room's middle: {:?}", p.rect);
}

/// The rooms switched under the scratchpad shown: it stays, its window
/// with the focus; hidden, the room shown then has it.
#[test]
fn rooms_switch_under_the_scratchpad() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_room(1);
    s.switch_room(m, -1);
    s.open(3);
    s.toggle_pad(m);
    s.send_to_pad();
    s.open_in(3, s.pad().unwrap());
    s.toggle_pad(m);
    s.toggle_pad(m);
    assert_eq!(s.focused(), Some(3));
    let (pad, rooms) = (s.pad(), [s.room_of(1), s.room_of(2)]);
    let on_screen = |s: &Space| {
        let room = s.room_rect(s.active_room(m).unwrap()).unwrap();
        let r = placed(s, 3).rect;
        (r.x - room.x, r.y - room.y)
    };
    assert_eq!(s.active_room(m), rooms[0]);
    let before = on_screen(&s);
    s.switch_room(m, 1);
    assert_eq!(s.active_room(m), rooms[1], "the next room under it");
    assert_eq!((s.pad(), s.pad_shown(), s.focused()), (pad, Some(m), Some(3)), "the same scratchpad, there still, with the focus");
    assert_eq!(on_screen(&s), before, "where it was on the screen");
    s.toggle_pad(m);
    assert_eq!((s.focused(), s.active_room(m)), (Some(2), rooms[1]), "hidden: the room shown has the focus, not the one before");
}

#[test]
fn on_a_tall_screen_the_scratchpad_comes_from_the_bottom() {
    let mut s = Space::new(Settings::default());
    let m = s.add_monitor("HDMI-A-1", Size { w: 1080.0, h: 1920.0 }, Axis::Vertical);
    s.open(1);
    s.send_to_pad();
    s.toggle_pad(m);
    let r = placed(&s, 1).rect;
    assert!(r.y >= 1920.0 / 2.0 - 1.0 && r.y + r.h <= 1920.0, "{r:?}");
}

#[test]
fn the_scratchpad_stands_where_the_rooms_windows_do() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    s.toggle_pad(m);
    let gap = s.settings.gap;
    let room = placed(&s, 1).rect;
    let area = s.pad_area(m, true).unwrap();
    assert_eq!((area.y, area.y + area.h), (room.y, room.y + room.h), "its edges where a room's window has them");
    assert_eq!(area.x, gap, "a gap in from the screen's edge, as a window is");
    let p = placed(&s, 2).rect;
    assert_eq!((p.y, p.y + p.h), (area.y + gap, area.y + area.h - gap), "its windows a gap inside it");
    assert!(p.h < room.h);
}

fn centre(s: &Space, w: WindowId) -> Point {
    let r = s.arrange().into_iter().find(|p| p.window == w).unwrap().rect;
    Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }
}

#[test]
fn a_lifted_window_leaves_a_placeholder_that_moves_where_it_would_land() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.open(3);
    let room = s.active_room(m).unwrap();
    assert!(s.lift(1));
    assert_eq!(order(&s, room), vec![HOLDER, 2, 3]);
    // Over the right half of 3: a column of its own after it.
    let c = centre(&s, 3);
    let r = s.arrange().into_iter().find(|p| p.window == 3).unwrap().rect;
    assert!(s.hold_over(room, Point { x: r.x + r.w * 0.8, y: c.y }));
    assert_eq!(order(&s, room), vec![2, 3, HOLDER]);
    // Over its lower quarter: in its column, under it.
    let r = s.arrange().into_iter().find(|p| p.window == 3).unwrap().rect;
    assert!(s.hold_over(room, Point { x: r.x + r.w / 2.0, y: r.y + r.h * 0.9 }));
    assert_eq!(order(&s, room), vec![2, 3, HOLDER]);
    assert_eq!(s.place(HOLDER).unwrap().spot.alone, false);
    // Let go: the window there, one change in the log.
    let to = s.drop_lifted().unwrap();
    assert_eq!(order(&s, room), vec![2, 3, 1]);
    assert_eq!(to.spot.row, 1);
    assert_eq!(s.focused(), Some(1));
    assert!(s.place(HOLDER).is_none());
    assert!(s.undo());
    assert_eq!(order(&s, room), vec![1, 2, 3]);
}

#[test]
fn a_lifted_window_put_back_goes_where_it_was() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    let room = s.active_room(m).unwrap();
    s.lift(2);
    let c = centre(&s, 1);
    s.hold_over(room, Point { x: c.x - 500.0, y: c.y });
    assert_eq!(order(&s, room), vec![HOLDER, 1]);
    s.cancel_lifted();
    assert_eq!(order(&s, room), vec![1, 2]);
    assert!(s.lifted().is_none());
}

#[test]
fn a_window_dragged_into_another_room_and_out_of_a_scratchpad() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    let pad = s.pad().unwrap();
    let room = s.active_room(m).unwrap();
    assert_eq!(order(&s, pad), vec![2]);
    // From the scratchpad onto the room under it.
    s.lift(2);
    let c = centre(&s, 1);
    s.hold_over(room, Point { x: c.x + 100.0, y: c.y });
    s.drop_lifted();
    assert_eq!(order(&s, room), vec![1, 2]);
    assert!(!s.in_pad(2));
    // Out of the scratchpad, a column of the usual width.
    let r1 = s.arrange().into_iter().find(|p| p.window == 1).unwrap().rect;
    let r2 = s.arrange().into_iter().find(|p| p.window == 2).unwrap().rect;
    assert_eq!(r1.w, r2.w);
    // And into an empty room down the line.
    let line = s.monitors()[0].rooms.clone();
    let empty = *line.last().unwrap();
    s.lift(1);
    let r = s.room_rect(empty).unwrap();
    s.hold_over(empty, Point { x: r.x + 10.0, y: r.y + 10.0 });
    s.drop_lifted();
    assert_eq!(s.room_of(1), Some(empty));
}

#[test]
fn a_placeholder_held_past_the_screen_brings_the_strip_along() {
    let (mut s, m) = space();
    for w in 1..=5 {
        s.open(w);
    }
    let room = s.active_room(m).unwrap();
    s.focus(1);
    // 5 is off the screen, right; lifted 1 held after it.
    s.lift(1);
    let r5 = s.arrange().into_iter().find(|p| p.window == 5).unwrap().rect;
    assert!(r5.x + r5.w > WIDE.w);
    s.hold_over(room, Point { x: r5.x + r5.w * 0.8, y: r5.y + r5.h / 2.0 });
    let h = s.holder_rect().unwrap();
    assert!(h.x >= 0.0 && h.x + h.w <= WIDE.w, "the placeholder in view: {h:?}");
}

fn rect_in(s: &Space, w: WindowId) -> Rect {
    s.arrange().into_iter().find(|p| p.window == w).unwrap().rect
}

#[test]
fn a_fullscreen_window_is_its_whole_room_while_its_column_is_shown() {
    let (mut s, _) = space();
    for w in 1..=3 {
        s.open(w);
    }
    s.focus(2);
    s.set_fullscreen(2, true);
    let room = s.room_rect(s.room_of(2).unwrap()).unwrap();
    assert_eq!(rect_in(&s, 2), room, "the whole room, bars and all");
    assert!(s.covers(2));
}

#[test]
fn from_a_fullscreen_window_the_focus_goes_to_the_next_column() {
    // Akusen, 2026-12-07: with a window fullscreen he could not move to
    // another column. As on niri, the strip scrolls it away.
    let (mut s, _) = space();
    for w in 1..=3 {
        s.open(w);
    }
    s.focus(2);
    s.set_fullscreen(2, true);
    s.focus_column(1);
    assert_eq!(s.focused(), Some(3));
    assert!(!s.covers(2), "no longer the screen");
    let room = s.room_rect(s.room_of(2).unwrap()).unwrap();
    let (full, next) = (rect_in(&s, 2), rect_in(&s, 3));
    assert!(next.x >= room.x && next.x + next.w <= room.x + room.w + 0.5, "the next column in view: {next:?}");
    assert!(full.x + full.w <= next.x, "the fullscreen one before it: {full:?}");
    s.focus_column(-1);
    assert!(s.covers(2));
    assert_eq!(rect_in(&s, 2), room, "back on it, edge to edge");
}

#[test]
fn a_fullscreen_window_sent_to_another_room_is_fullscreen_there() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    s.set_fullscreen(2, true);
    s.send_to_room(1);
    let room = s.room_rect(s.room_of(2).unwrap()).unwrap();
    assert_eq!(rect_in(&s, 2), room);
    s.set_fullscreen(2, false);
    assert_ne!(rect_in(&s, 2), room, "back to a column");
}

#[test]
fn a_floating_window_lifted_over_the_tiles_is_tiled_where_it_is_let_go() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.open_floating(9, Size { w: 400.0, h: 300.0 });
    let room = s.active_room(m).unwrap();
    assert!(s.lift_floating(9));
    assert!(s.lifted_floating() && !s.is_floating(9));
    assert!(s.place(HOLDER).is_none(), "no placeholder until it is held over the tiles");
    let r = s.arrange().into_iter().find(|p| p.window == 2).unwrap().rect;
    assert!(s.hold_over(room, Point { x: r.x + r.w * 0.8, y: r.y + r.h / 2.0 }));
    s.drop_lifted();
    assert!(!s.is_floating(9));
    assert_eq!(order(&s, room), vec![1, 2, 9]);
    assert_eq!(s.focused(), Some(9));
}

#[test]
fn a_floating_window_lifted_and_put_back_floats_where_it_was() {
    let (mut s, _) = space();
    s.open(1);
    s.open_floating(9, Size { w: 400.0, h: 300.0 });
    let before = s.arrange().into_iter().find(|p| p.window == 9).unwrap().rect;
    assert!(s.lift_floating(9));
    s.cancel_lifted();
    assert!(s.is_floating(9));
    assert_eq!(s.arrange().into_iter().find(|p| p.window == 9).unwrap().rect, before);
}

#[test]
fn a_scratchpad_drawn_back_leaves_a_strip_on_the_screen() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    s.toggle_pad(m);
    let whole = s.pad_area(m, true).unwrap();
    assert!(s.set_pad_peek(true));
    let back = s.pad_area(m, true).unwrap();
    assert_eq!(back.w, whole.w, "moved, not resized: its windows keep their size");
    assert!((back.x + back.w - (whole.x + crate::pads::STRIP)).abs() < 1e-6, "a strip left: {back:?}");
    assert_eq!(placed(&s, 2).rect.w, {
        s.set_pad_peek(false);
        placed(&s, 2).rect.w
    });
    // Hidden, it is not drawn back any more.
    s.set_pad_peek(true);
    s.toggle_pad(m);
    assert!(!s.pad_peeking());
}

#[test]
fn a_pointer_at_the_screens_edge_stays_over_the_scratchpad() {
    // Akusen, 2026-12-07: held at the very edge while moving a window, the
    // pointer was on the strip but in the gap left of the whole, and the
    // scratchpad came and went at every motion.
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    s.toggle_pad(m);
    let screen = s.room_rect(s.active_room(m).unwrap()).unwrap();
    let edge = Point { x: screen.x, y: screen.y + screen.h / 2.0 };
    let whole = s.pad_area(m, true).unwrap();
    assert!(!whole.contains(edge), "the pad stands a gap in from the edge");
    s.set_pad_peek(true);
    let strip = s.pad_reach(m).unwrap();
    s.set_pad_peek(false);
    let reach = s.pad_reach(m).unwrap();
    assert!(strip.contains(edge) && reach.contains(edge));
    assert!(strip.x >= reach.x && strip.x + strip.w <= reach.x + reach.w, "the strip lies inside the whole");
    assert_eq!(reach.x + reach.w, whole.x + whole.w, "its inner edge is the pad's");
}

#[test]
fn a_scratchpad_and_its_windows_are_a_third_of_the_screen() {
    // Akusen, 2026-12-07: half covered the left of two half-screen windows.
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.send_to_pad();
    s.toggle_pad(m);
    let usable = s.monitors()[0].usable;
    let area = s.pad_area(m, true).unwrap();
    assert!((area.w - (usable.w - s.settings.gap) / 3.0).abs() < s.settings.gap * 2.0, "{area:?}");
    let w = placed(&s, 2).rect.w;
    assert!(w <= area.w && w > area.w - 3.0 * s.settings.gap, "its window as wide as it: {w}");
}

#[test]
fn a_monitor_layout_changed_reaches_rooms_with_windows() {
    let (mut s, m) = space();
    for w in 1..=3 {
        s.open(w);
    }
    let room = s.active_room(m).unwrap();
    s.set_monitor_layout(m, Layout::Dwindle);
    assert_eq!(s.room(room).unwrap().layout(), Layout::Dwindle);
    let (a, b, c) = (placed(&s, 1).rect, placed(&s, 2).rect, placed(&s, 3).rect);
    assert!(b.x > a.x + a.w && c.x > b.x + b.w, "laid out as dwindle: {a:?} {b:?} {c:?}");
    // Given its own by hand, a room keeps it through a reload that leaves
    // the monitor's as it was.
    s.set_room_layout(room, Layout::Scrolling);
    s.set_monitor_layout(m, Layout::Dwindle);
    assert_eq!(s.room(room).unwrap().layout(), Layout::Scrolling);
    s.set_monitor_layout(m, Layout::Scrolling);
    s.set_monitor_layout(m, Layout::Dwindle);
    assert_eq!(s.room(room).unwrap().layout(), Layout::Dwindle, "changed again: it follows");
}

#[test]
fn a_dwindle_cut_is_moved_by_the_edge_over_it() {
    let (mut s, m) = space();
    for w in 1..=3 {
        s.open(w);
    }
    let room = s.active_room(m).unwrap();
    s.set_room_layout(room, Layout::Dwindle);
    let (a, b, c) = (placed(&s, 1).rect, placed(&s, 2).rect, placed(&s, 3).rect);
    // On a wide screen what is left after 1 is still wider than tall: 1, 2
    // and 3 side by side.
    assert!(b.x > a.x + a.w && c.x > b.x + b.w, "{a:?} {b:?} {c:?}");
    // The zone's own edge is no cut; 2's left edge is 1's cut, 3's 2's.
    assert!(s.dwindle_cut(1, true, false).is_none());
    let first = s.dwindle_cut(2, true, false).expect("1's cut");
    assert_eq!(first.window, 1);
    assert_eq!(s.dwindle_cut(1, true, true).map(|c| c.window), Some(1), "the same from its own side");
    assert_eq!(s.dwindle_cut(3, true, false).map(|c| c.window), Some(2));
    assert!(s.dwindle_cut(3, false, false).is_none(), "no cut over it");
    // Moved right: 1 wider, 2 still beside it (what is left after 1, now
    // taller than wide, is cut across: 2 over 3, as dwindle cuts).
    s.move_dwindle_cut(&first, first.region.x + first.region.w * 0.7);
    let (a2, b2) = (placed(&s, 1).rect, placed(&s, 2).rect);
    // The line where the pointer put it: 1 ends half a gap before it.
    assert!((a2.x + a2.w - (first.region.x + first.region.w * 0.7 - s.settings.gap / 2.0)).abs() < 1.0, "{a2:?}");
    assert!((b2.x - (a2.x + a2.w) - s.settings.gap).abs() < 1.0, "a gap between them");
    // Never past a tenth.
    s.move_dwindle_cut(&first, first.region.x + first.region.w * 2.0);
    assert!(placed(&s, 2).rect.w >= first.region.w * 0.09);
}

#[test]
fn rooms_are_put_back_in_order() {
    let (mut s, m) = space();
    // Three windows in three rooms, as a session restored brings them, out
    // of order.
    s.open(1);
    let line = s.monitors()[0].rooms.clone();
    s.open_in(2, line[1]);
    let line = s.monitors()[0].rooms.clone();
    s.open_in(3, line[2]);
    let line = s.monitors()[0].rooms.clone();
    let (a, b, c) = (line[0], line[1], line[2]);
    s.order_rooms(m, &[c, a]);
    let now = s.monitors()[0].rooms.clone();
    assert_eq!(&now[..3], &[c, a, b], "the given first, the rest after as they were");
    assert!(s.rooms[&now[3]].is_empty(), "the line still ends in its empty room");
    assert_eq!(order(&s, now[0]), vec![3]);
}

#[test]
fn a_lifted_window_holds_the_rooms_still_until_let_go() {
    let (mut s, _) = space();
    s.open(1);
    s.open(2);
    let line = s.monitors()[0].rooms.clone();
    assert_eq!(line.len(), 2);
    let (from, empty) = (line[0], line[1]);
    // Held over the empty room at the end, then over it again and back:
    // no room comes or goes while the window moves.
    s.lift(2);
    let r = s.room_rect(empty).unwrap();
    s.hold_over(empty, Point { x: r.x + 10.0, y: r.y + 10.0 });
    assert_eq!(s.monitors()[0].rooms, line);
    let r = s.room_rect(from).unwrap();
    s.hold_over(from, Point { x: r.x + r.w - 10.0, y: r.y + 10.0 });
    assert_eq!(s.monitors()[0].rooms, line);
    let r = s.room_rect(empty).unwrap();
    s.hold_over(empty, Point { x: r.x + 10.0, y: r.y + 10.0 });
    assert_eq!(s.monitors()[0].rooms, line);
    // Let go there: one empty room after it again.
    s.drop_lifted();
    assert_eq!(s.room_of(2), Some(empty));
    let after = s.monitors()[0].rooms.clone();
    assert_eq!(after.len(), 3);
    assert_eq!(&after[..2], &line[..]);
}

#[test]
fn a_lone_window_does_not_trade_places_with_the_empty_room_after_it() {
    let (mut s, _) = space();
    s.open(1);
    let line = s.monitors()[0].rooms.clone();
    let (from, empty) = (line[0], line[1]);
    s.lift(1);
    let r = s.room_rect(empty).unwrap();
    s.hold_over(empty, Point { x: r.x + 10.0, y: r.y + 10.0 });
    // It would only trade places with the empty room: it stays.
    assert_eq!(s.monitors()[0].rooms, line);
    s.drop_lifted();
    assert_eq!(s.room_of(1), Some(from));
    assert_eq!(s.monitors()[0].rooms, line);
}

#[test]
fn a_lone_window_further_up_still_goes_to_the_empty_room() {
    let (mut s, m) = space();
    s.open(1);
    s.switch_room(m, 1);
    s.open(2);
    let line = s.monitors()[0].rooms.clone();
    assert_eq!(line.len(), 3);
    let empty = line[2];
    s.lift(1);
    let r = s.room_rect(empty).unwrap();
    s.hold_over(empty, Point { x: r.x + 10.0, y: r.y + 10.0 });
    s.drop_lifted();
    assert_eq!(s.room_of(1), Some(empty));
}

#[test]
fn a_dialog_stays_over_the_window_it_belongs_to() {
    let (mut s, _) = space();
    let floats = |s: &Space| -> Vec<WindowId> { s.arrange().into_iter().filter(|p| p.floating).map(|p| p.window).collect() };
    // A chooser, its "replace?" over it (smaller, in the middle of both).
    s.open_floating(1, Size { w: 1200.0, h: 900.0 });
    s.open_floating(2, Size { w: 400.0, h: 200.0 });
    s.set_parent(2, Some(1));
    s.open_floating(3, Size { w: 600.0, h: 600.0 });
    assert_eq!(floats(&s), vec![1, 2, 3]);
    // The chooser focused (the pointer over it): its dialog comes up with it.
    s.focus(1);
    assert_eq!(floats(&s), vec![3, 1, 2]);
    let middle = Point { x: WIDE.w / 2.0, y: WIDE.h / 2.0 };
    assert_eq!(s.window_at(middle), Some(2), "the dialog is what a press reaches");
    // The other window raised goes over both, the pair kept together.
    s.focus(3);
    assert_eq!(floats(&s), vec![1, 2, 3]);
    // Gone, the dialog no longer holds anything over.
    s.close(2);
    s.focus(1);
    assert_eq!(floats(&s), vec![3, 1]);
    assert_eq!(s.parent_of(2), None);
}

#[test]
fn a_dialog_is_one_of_every_window_under_it() {
    let (mut s, _) = space();
    s.open(1);
    s.open_floating(2, Size { w: 400.0, h: 200.0 });
    s.open_floating(3, Size { w: 200.0, h: 100.0 });
    s.set_parent(2, Some(1));
    s.set_parent(3, Some(2));
    assert!(s.is_dialog_of(2, 1) && s.is_dialog_of(3, 2) && s.is_dialog_of(3, 1));
    assert!(!s.is_dialog_of(1, 2) && !s.is_dialog_of(1, 1) && !s.is_dialog_of(2, 3));
    // Each the other's (a program may say so): it ends all the same.
    s.set_parent(2, Some(3));
    assert!(!s.is_dialog_of(2, 1) && !s.is_dialog_of(2, 2));
}

/// Akusen, 2026-12-14: a window selected, then sent into the hidden
/// scratchpad, kept taking the keys meant for the focused one (sent out
/// again instead of Element going in, closed instead of it), out of sight.
#[test]
fn a_selection_out_of_sight_steers_nothing() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.focus(1);
    s.select(1, true);
    s.send_to_pad();
    assert!(s.in_pad(1));
    assert_eq!(s.pad_shown(), None);
    s.focus(2);
    assert_eq!(s.targets(), [2]);
    s.send_to_pad();
    assert!(s.in_pad(2));
    // Shown again, the selection is there to act on.
    s.toggle_pad(m);
    assert_eq!(s.targets(), [1]);
    // In a room the monitor no longer shows, neither.
    let (mut s, m) = space();
    s.open(3);
    s.select(3, true);
    s.switch_room(m, 1);
    s.open(4);
    assert_eq!(s.targets(), [4]);
}

/// Focused in place (the overview, the pointer over it): no room shown
/// changes and nothing scrolls, a fullscreen window's room neither; what a
/// key does next is done to it; given back, the room shown has the focus.
#[test]
fn a_window_focused_in_place_moves_nothing() {
    let (mut s, m) = space();
    for w in 1..=6 {
        s.open(w);
    }
    let far = s.room_of(1).unwrap();
    s.switch_room(m, 1);
    s.open(7);
    let shown = s.active_room(m).unwrap();
    let before = s.arrange();
    s.focus_in_place(1);
    assert_eq!((s.focused(), s.targets()), (Some(1), vec![1]));
    assert_eq!(s.active_room(m), Some(shown));
    assert_eq!(s.arrange(), before, "nothing scrolls");
    // Its screen changed, or another closed: still not shown.
    s.set_monitor_usable(m, Rect::new(0.0, 40.0, WIDE.w, WIDE.h - 40.0));
    s.set_fullscreen(1, true);
    s.focus_in_place(1);
    s.close(5);
    assert_eq!((s.focused(), s.active_room(m)), (Some(1), Some(shown)));
    s.set_fullscreen(1, false);
    s.focus_in_place(1);
    s.focus_seen(m);
    assert_eq!((s.focused(), s.active_room(m)), (Some(7), Some(shown)));
    // Gone to, its room shows whole the window it remembers.
    s.switch_room(m, -1);
    assert_eq!((s.focused(), s.active_room(m)), (Some(1), Some(far)));
    let r = s.arrange().into_iter().find(|p| p.window == 1).unwrap().rect;
    assert!(r.x >= 0.0 && r.x + r.w <= WIDE.w, "in view: {r:?}");
}

/// Sent to the room beside, a column keeps the width a hand gave it
/// (Akusen: it came back to half).
#[test]
fn a_window_sent_to_another_room_keeps_its_width() {
    let (mut s, m) = space();
    s.open(1);
    s.open(2);
    s.focus(2);
    s.resize_column(0.2);
    let wide = s.column_width(2).unwrap();
    assert!((wide - s.settings.column).abs() > 0.1, "widened: {wide}");
    s.send_to_room(1);
    assert_ne!(s.room_of(2), s.room_of(1));
    assert!((s.column_width(2).unwrap() - wide).abs() < 1e-9, "kept {wide}, now {:?}", s.column_width(2));
    let _ = m;
}

/// A monitor gone and back: its rooms wait on the first one left and return
/// to it in their order, the one it showed shown, a window opened in them
/// meanwhile too. What the other shows does not change under the person.
#[test]
fn rooms_return_to_their_monitor() {
    let mut s = Space::new(Settings::default());
    let a = s.add_monitor("A", WIDE, Axis::Horizontal);
    let b = s.add_monitor("B", WIDE, Axis::Horizontal);
    s.set_active_monitor(a);
    s.open(1);
    s.set_active_monitor(b);
    s.open(2);
    s.switch_room(b, 1);
    s.open(3);
    let of = |s: &Space, w: u64| s.room_of(w).unwrap();
    let (one, two, three) = (of(&s, 1), of(&s, 2), of(&s, 3));

    s.remove_monitor(b);
    assert_eq!(s.monitors()[0].rooms[..3], [one, two, three]);
    // Twice gone, home is still the first.
    let c = s.add_monitor("C", WIDE, Axis::Horizontal);
    assert_eq!(s.monitors()[1].rooms.len(), 1, "C takes none of them");
    s.remove_monitor(a);
    let a = s.add_monitor("A", WIDE, Axis::Horizontal);
    assert_eq!(s.monitor_of_room(one), Some(a));
    assert_eq!(s.monitor_of_room(two), Some(c));

    let b = s.add_monitor("B", WIDE, Axis::Horizontal);
    let m = s.monitor(b).unwrap();
    assert_eq!(m.rooms[..2], [two, three]);
    assert_eq!(m.shown(), Some(three));
    assert_eq!(s.monitor(a).unwrap().shown(), Some(one));
    assert!(s.monitors().iter().all(|m| s.room(*m.rooms.last().unwrap()).unwrap().is_empty()), "an empty room at each end");
}

#[test]
fn a_new_tile_that_is_to_float_leaves_its_room_as_it_was() {
    let (mut s, m) = space();
    for w in 1..=4 {
        s.open(w);
    }
    s.focus(2);
    let room = s.active_room(m).unwrap();
    let was = s.arrange();
    let before = s.room(room).cloned();
    let size = Size { w: 400.0, h: 300.0 };
    s.open(9);
    assert_ne!(s.arrange().iter().filter(|p| p.window != 9).copied().collect::<Vec<_>>(), was, "opening it moved the others");
    assert!(s.untile_new(9, before.clone(), size));
    assert!(s.is_floating(9));
    assert_eq!(s.arrange().iter().filter(|p| p.window != 9).copied().collect::<Vec<_>>(), was);
    // Another window gone since: it does not come back.
    s.close(9);
    let before = s.room(room).cloned();
    s.open(9);
    s.close(4);
    assert!(s.untile_new(9, before, size));
    assert!(s.room_of(4).is_none() && s.is_floating(9));
    assert!(!s.untile_new(9, None, size), "floating already");
}
