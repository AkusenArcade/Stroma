use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("stroma-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn no_file_is_the_defaults_with_keys_to_leave_by() {
    let d = Dir::new("none");
    let c = load(&d.0.join("config.toml")).unwrap().config;
    assert_eq!(c.layout, Layout::default());
    assert!(c.input.keyboard.numlock && c.input.focus_follows_mouse);
    assert!(c.keybinds.iter().any(|b| b.action == Action::Quit));
}

#[test]
fn the_users_file_wins_over_what_it_includes_key_by_key() {
    let d = Dir::new("include");
    d.write("bioma.toml", "[layout]\ngap = 20\ncolumn = 0.6\n[keybinds]\n\"Mod+T\" = \"spawn floema\"\n\"Mod+Q\" = \"close-window\"\n");
    let p = d.write("config.toml", "include = [\"bioma.toml\"]\n[layout]\ngap = 8\n[keybinds]\n\"Mod+T\" = \"spawn ghostty\"\n");
    let loaded = load(&p).unwrap();
    let c = loaded.config;
    assert_eq!((c.layout.gap, c.layout.column), (8.0, 0.6));
    let t = c.keybinds.iter().find(|b| b.chord.key == "T").unwrap();
    assert_eq!(t.action, Action::Spawn("ghostty".into()));
    // Bioma's other bind stays, and Stroma's own keys lie under both.
    assert_eq!(c.keybinds.iter().filter(|b| b.chord.key == "T").count(), 1);
    assert!(c.keybinds.iter().any(|b| b.chord.key == "Q" && b.action == Action::CloseWindow(None)));
    assert!(c.keybinds.iter().any(|b| b.action == Action::Quit));
    assert_eq!(loaded.files.len(), 2);
}

#[test]
fn a_missing_include_is_nothing_yet() {
    let d = Dir::new("missing");
    let p = d.write("config.toml", "include = [\"bioma.toml\"]\n");
    assert!(load(&p).is_ok());
}

#[test]
fn a_typo_is_said_and_the_last_good_configuration_stays() {
    let d = Dir::new("typo");
    let p = d.write("config.toml", "[layout]\ngap = 6\n");
    let (mut k, problem) = Keeper::open(p.clone());
    assert!(problem.is_none());
    std::fs::write(&p, "[layout]\ngapp = 6\n").unwrap();
    let e = k.reload().unwrap_err();
    assert!(e.contains("gapp"), "{e}");
    assert_eq!(k.config().layout.gap, 6.0);
}

#[test]
fn a_wrong_bind_names_itself() {
    let d = Dir::new("bind");
    let p = d.write("config.toml", "[keybinds]\n\"Mod+Hyper+X\" = \"quit\"\n\"Mod+Y\" = \"focus-column left\"\n");
    let e = load(&p).unwrap_err();
    assert!(e.contains("Hyper") && e.contains("Mod+Y"), "{e}");
}

#[test]
fn a_file_including_itself_stops() {
    let d = Dir::new("loop");
    let p = d.write("config.toml", "include = [\"config.toml\"]\n");
    assert!(load(&p).unwrap_err().contains("too deep"));
}

#[test]
fn modes_and_monitors_are_read() {
    let d = Dir::new("modes");
    let p = d.write(
        "config.toml",
        "[[monitor]]\nname = \"HDMI-A-1\"\nvertical = true\naxis = \"vertical\"\n\n[modes.resize]\n\"Left\" = \"move-column -1\"\n\"Escape\" = \"leave-mode\"\n",
    );
    let c = load(&p).unwrap().config;
    assert_eq!(c.monitors[0].axis, Axis::Vertical);
    assert_eq!(c.modes["resize"].len(), 2);
}

#[test]
fn a_monitor_mode_is_read_and_a_wrong_one_refused() {
    use crate::ModeAsked;
    assert_eq!(ModeAsked::parse("2560x1440@143.912"), Some(ModeAsked { size: (2560, 1440), refresh: Some(143_912) }));
    assert_eq!(ModeAsked::parse("1920x1080"), Some(ModeAsked { size: (1920, 1080), refresh: None }));
    for wrong in ["1920", "1920x", "x1080", "0x1080", "1920x1080@", "1920x1080@fast", "1920x1080@0"] {
        assert_eq!(ModeAsked::parse(wrong), None, "{wrong}");
    }
    let d = Dir::new("monitor-mode");
    d.write("bioma-monitors.toml", "[[monitor]]\nname = \"DP-1\"\nmode = \"3440x1440@100\"\n");
    let p = d.write("config.toml", "include = [\"bioma-monitors.toml\"]\n[[monitor]]\nname = \"DP-1\"\nvrr = \"on\"\n");
    let c = load(&p).unwrap().config;
    assert_eq!(c.monitors[0].mode_asked(), Some(ModeAsked { size: (3440, 1440), refresh: Some(100_000) }), "joined key by key");
    let p = d.write("config.toml", "[[monitor]]\nname = \"DP-1\"\nmode = \"fast\"\n");
    assert!(load(&p).unwrap_err().contains("monitor DP-1: mode `fast`"));
}

#[test]
fn rooms_and_rules_read_and_match() {
    let dir = std::env::temp_dir().join(format!("stroma-config-rules-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("config.toml");
    std::fs::write(&f, "[[room]]\nname = \"web\"\n\n[[rule]]\napp-id = \"^firefox$\"\nroom = \"web\"\n\n[[rule]]\ntitle = \"Picture-in-Picture\"\nfloating = true\nsize = [480, 270]\n").unwrap();
    let c = crate::load(&f).unwrap().config;
    assert_eq!(c.rooms[0].name, "web");
    assert!(c.rules[0].matches("firefox", "anything", false) && !c.rules[0].matches("firefox-esr", "", false));
    assert!(c.rules[1].matches("firefox", "Picture-in-Picture", false) && c.rules[1].floating == Some(true));
    // Mistakes are said, the file refused as a whole.
    std::fs::write(&f, "[[rule]]\napp-id = \"(\"\n").unwrap();
    assert!(crate::load(&f).unwrap_err().contains("rule 1: app-id"));
    std::fs::write(&f, "[[rule]]\nroom = \"nowhere\"\n").unwrap();
    assert!(crate::load(&f).unwrap_err().contains("no room `nowhere`"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lists_are_joined_and_the_later_rule_wins() {
    let d = Dir::new("lists");
    d.write("bioma.toml", "startup = [\"a\"]\n[[room]]\nname = \"web\"\n[[rule]]\napp-id = \"x\"\nfloating = true\n");
    let p = d.write(
        "config.toml",
        "include = [\"bioma.toml\"]\nstartup = [\"b\"]\n[[room]]\nname = \"web\"\nmonitor = \"DP-1\"\n[[room]]\nname = \"mail\"\n[[rule]]\napp-id = \"x\"\nfloating = false\n",
    );
    let c = load(&p).unwrap().config;
    assert_eq!(c.startup, ["a", "b"]);
    assert_eq!(c.rooms.len(), 2);
    assert_eq!(c.rooms[0].monitor.as_deref(), Some("DP-1"), "the later says, where the first stood");
    assert_eq!(c.rules.len(), 2);
    assert_eq!(c.rules[1].floating, Some(false));
}

#[test]
fn a_file_of_biomas_is_included_and_wins_over_the_main_one() {
    let d = Dir::new("write");
    let main = d.write("config.toml", "# mine\n[layout]\ngap = 8 # tight\ncolumn = 0.6\n\n[input]\nwarp = false\n");
    edit::write_included(&main, "bioma-settings.toml", "[layout]\ngap = 20\n").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.starts_with("include = [\"bioma-settings.toml\"]") || text.contains("include = [\"bioma-settings.toml\"]"), "{text}");
    assert!(text.contains("# mine") && text.contains("column = 0.6") && !text.contains("gap"), "{text}");
    let c = load(&main).unwrap().config;
    assert_eq!((c.layout.gap, c.layout.column, c.input.warp), (20.0, 0.6, false));
    // Written again: included once.
    edit::write_included(&main, "bioma-settings.toml", "[layout]\ngap = 4\n").unwrap();
    assert_eq!(std::fs::read_to_string(&main).unwrap().matches("bioma-settings.toml").count(), 1);
    assert_eq!(load(&main).unwrap().config.layout.gap, 4.0);
}

#[test]
fn a_change_that_would_not_read_writes_nothing() {
    let d = Dir::new("refuse");
    let main = d.write("config.toml", "[layout]\ngap = 8\n");
    let e = edit::write_included(&main, "bioma-settings.toml", "[layout]\ngapp = 20\n").unwrap_err();
    assert!(e.contains("gapp"), "{e}");
    assert_eq!(std::fs::read_to_string(&main).unwrap(), "[layout]\ngap = 8\n");
    assert!(!d.0.join("bioma-settings.toml").exists());
    assert!(edit::write_included(&main, "../x.toml", "").is_err());
    assert!(edit::write_included(&main, "config.toml", "").is_err());
}

#[test]
fn no_main_file_is_made_with_the_include() {
    let d = Dir::new("nomain");
    let main = d.0.join("config.toml");
    edit::write_included(&main, "bioma-settings.toml", "[input]\nwarp = false\n").unwrap();
    assert!(std::fs::read_to_string(&main).unwrap().contains("include = [\"bioma-settings.toml\"]"));
    assert!(!load(&main).unwrap().config.input.warp);
}

#[test]
fn the_first_bind_elsewhere_keeps_stromas_own() {
    let d = Dir::new("firstbind");
    let main = d.0.join("config.toml");
    edit::bind(&main, "bioma-binds.toml", "Mod+T", "spawn floema", Some("Files")).unwrap();
    let c = load(&main).unwrap().config;
    assert!(c.keybinds.iter().any(|b| b.action == Action::Quit), "Stroma's own are kept");
    assert!(c.keybinds.iter().any(|b| b.action == Action::Spawn("floema".into())));
    let list = edit::binds(&main).unwrap();
    let t = list.iter().find(|b| b.chord == "Mod+T").unwrap();
    assert_eq!((t.title.as_deref(), t.file.ends_with("bioma-binds.toml")), (Some("Files"), true));
    // Binding a chord the main file has takes it out of the main file.
    edit::bind(&main, "bioma-binds.toml", "Mod+Q", "spawn other", None).unwrap();
    let list = edit::binds(&main).unwrap();
    assert_eq!(list.iter().filter(|b| b.chord == "Mod+Q").count(), 1);
}

#[test]
fn a_bind_is_rekeyed_and_removed_where_it_stands() {
    let d = Dir::new("rekey");
    let main = d.write("config.toml", "[keybinds]\n# leave\n\"Mod+Shift+E\" = \"quit\" # Leave\n\"Mod+Q\" = \"close-window\"\n");
    edit::rebind(&main, &main, "Shift+Mod+E", "Mod+Alt+E").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert_eq!(text, "[keybinds]\n# leave\n\"Mod+Alt+E\" = \"quit\" # Leave\n\"Mod+Q\" = \"close-window\"\n");
    let list = edit::binds(&main).unwrap();
    assert_eq!(list.iter().find(|b| b.chord == "Mod+Alt+E").and_then(|b| b.title.as_deref()), Some("Leave"));
    edit::unbind(&main, &main, "Mod+Q").unwrap();
    assert_eq!(std::fs::read_to_string(&main).unwrap(), "[keybinds]\n# leave\n\"Mod+Alt+E\" = \"quit\" # Leave\n");
    assert!(edit::unbind(&main, &main, "Mod+Q").is_err());
    assert!(edit::rebind(&main, &main, "Mod+Alt+E", "Mod+Hyper+E").is_err());
}

/// One of Stroma's own keys changed is written into the main file as that
/// change alone: the key taken away (`"none"`), the new one bound. The
/// others stay Stroma's, so a later version's reach this file too.
#[test]
fn stromas_own_keys_are_changed_in_the_main_file() {
    let d = Dir::new("own");
    let main = d.0.join("config.toml");
    let empty = Path::new("");
    edit::rebind(&main, empty, "Mod+Q", "Mod+W").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.contains("\"Mod+Q\" = \"none\"") && text.contains("\"Mod+W\" = \"close-window\""), "{text}");
    let list = edit::binds(&main).unwrap();
    let mine = main.display().to_string();
    assert!(list.iter().any(|b| b.chord == "Mod+W" && b.action == "close-window" && b.file == mine));
    assert!(!list.iter().any(|b| b.chord == "Mod+Q"));
    assert!(list.iter().any(|b| b.chord == "Mod+Shift+E" && b.file.is_empty()), "the others still Stroma's");
    // Mod+W is the file's now, not one of Stroma's own.
    assert!(edit::unbind(&main, empty, "Mod+W").is_err());
    edit::unbind(&main, &main, "Mod+W").unwrap();
    edit::unbind(&main, empty, "Mod+Shift+E").unwrap();
    let c = load(&main).unwrap().config;
    assert!(!c.keybinds.iter().any(|b| b.action == Action::Quit || b.action == Action::CloseWindow(None)), "{:?}", c.keybinds);
}

/// A key of Stroma's own taken away in the main file (`"none"`), then given
/// to a bind of an included one: it does what it was given, where the main
/// file's `"none"`, laid over it, left the key dead.
#[test]
fn a_key_taken_away_can_be_given_to_an_included_files_bind() {
    let d = Dir::new("given");
    let main = d.write("config.toml", "include = [\"bioma-binds.toml\"]\n");
    let own = d.write("bioma-binds.toml", "[keybinds]\n\"Print\" = \"spawn shot\" # Capture\n");
    edit::unbind(&main, Path::new(""), "Mod+Shift+S").unwrap();
    edit::rebind(&main, &own, "Print", "Mod+Shift+S").unwrap();
    let binds = load(&main).unwrap().config.keybinds;
    assert!(binds.iter().any(|b| b.action == Action::Spawn("shot".into())), "{binds:?}");
    assert!(!std::fs::read_to_string(&main).unwrap().contains("none"));
    // A key taken away and given to nothing stays so.
    edit::unbind(&main, Path::new(""), "Mod+Q").unwrap();
    edit::rebind(&main, &own, "Mod+Shift+S", "Print").unwrap();
    assert!(!load(&main).unwrap().config.keybinds.iter().any(|b| b.action == Action::CloseWindow(None)));
}

/// A file binding keys of its own still gets Stroma's (new ones too); a key
/// it binds is its own, and `"none"` takes one of Stroma's away (Akusen
/// 2026-12-14: Mod+B his browser, his copy of the defaults kept every new
/// key out).
#[test]
fn stromas_own_keys_lie_under_a_files() {
    let d = Dir::new("under");
    let p = d.write("config.toml", "[keybinds]\n\"Super+B\" = \"spawn zen\"\n\"Mod+Shift+V\" = \"none\"\n");
    let c = load(&p).unwrap().config;
    let b: Vec<_> = c.keybinds.iter().filter(|b| b.chord.key.eq_ignore_ascii_case("b")).map(|b| (b.chord.mods, b.action.clone())).collect();
    assert!(b.contains(&(crate::mods::SUPER, Action::Spawn("zen".into()))), "{b:?}");
    assert!(b.iter().all(|(m, a)| *m & crate::mods::SHIFT != 0 || *a == Action::Spawn("zen".into())), "Stroma's plain Mod+B is gone: {b:?}");
    assert!(c.keybinds.iter().any(|b| b.action == Action::ToggleGroup));
    assert!(!c.keybinds.iter().any(|b| b.action == Action::ToggleFloating));
    let list = edit::binds(&p).unwrap();
    assert!(!list.iter().any(|b| b.action == "none"));
}

#[test]
fn own_keys_false_leaves_the_files_binds_alone() {
    let d = Dir::new("own-keys");
    let p = d.write("config.toml", "own-keys = false\n\n[keybinds]\n\"Mod+L\" = \"quit\"\n\"Mod+T\" = \"none\"\n");
    let loaded = load(&p).unwrap();
    assert!(!loaded.own_keys);
    let actions: Vec<_> = loaded.config.keybinds.iter().map(|b| b.action.clone()).collect();
    assert_eq!(actions, vec![Action::Quit]);
    let list = edit::binds(&p).unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    // No keys at all: a login screen's.
    let p = d.write("config.toml", "own-keys = false\n");
    assert!(load(&p).unwrap().config.keybinds.is_empty());
    assert!(edit::binds(&p).unwrap().is_empty());
    let p = d.write("config.toml", "own-keys = \"no\"\n");
    assert!(load(&p).is_err());
}

#[test]
fn a_bind_may_run_while_locked() {
    let d = Dir::new("locked");
    let p = d.write("config.toml", "[keybinds]\n\"XF86AudioMute\" = { action = \"spawn mute\", when-locked = true } # Mute\n\"Mod+T\" = \"spawn t\"\n");
    let c = load(&p).unwrap().config;
    let mute = c.keybinds.iter().find(|b| b.chord.key == "XF86AudioMute").unwrap();
    assert!(mute.when_locked);
    assert!(!c.keybinds.iter().find(|b| b.chord.key == "T").unwrap().when_locked);
    let list = edit::binds(&p).unwrap();
    let m = list.iter().find(|b| b.chord == "XF86AudioMute").unwrap();
    assert_eq!((m.action.as_str(), m.title.as_deref()), ("spawn mute", Some("Mute")));
    d.write("config.toml", "[keybinds]\n\"Mod+T\" = { action = \"spawn t\", when_locked = true }\n");
    assert!(load(&p).unwrap_err().contains("`when_locked` is not a bind's option"));
}

#[test]
fn a_bind_taken_from_the_main_file_stays_as_a_comment() {
    let d = Dir::new("comment");
    let main = d.write("config.toml", "[layout]\ngap = 8\n\n[keybinds]\n# my launcher\n\"Super+Space\" = \"spawn fuzzel\" # Launcher\n\"Mod+Return\" = \"spawn foot\"\n");
    edit::write_included(&main, "bioma-binds.toml", "[keybinds]\n\"Super+Space\" = \"spawn bioma\"\n").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert_eq!(
        text,
        "include = [\"bioma-binds.toml\"]\n\n[layout]\ngap = 8\n\n[keybinds]\n# my launcher\n# \"Super+Space\" = \"spawn fuzzel\"  # the key is bioma-binds.toml's now\n\"Mod+Return\" = \"spawn foot\"\n"
    );
    // The last one taken, and then every one: still read.
    edit::write_included(&main, "bioma-binds.toml", "[keybinds]\n\"Super+Space\" = \"spawn bioma\"\n\"Mod+Return\" = \"spawn x\"\n").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.contains("# \"Mod+Return\" = \"spawn foot\"  # the key is bioma-binds.toml's now"), "{text}");
    let c = load(&main).unwrap().config;
    let ret: Vec<_> = c.keybinds.iter().filter(|b| b.chord.key == "Return").collect();
    assert_eq!((ret.len(), &ret[0].action), (1, &Action::Spawn("x".into())));
}

/// Bioma's file places a monitor, the person's own sets its refresh: one
/// monitor, both said, the person's file winning where both say a thing.
#[test]
fn a_monitor_named_twice_is_one_monitor_with_both_said() {
    let d = Dir::new("monitor-twice");
    d.write("bioma-monitors.toml", "[[monitor]]\nname = \"HDMI-A-1\"\nposition = [0, 1440]\nvrr = \"on\"\n\n[[monitor]]\nname = \"DP-1\"\nposition = [0, 0]\n");
    let p = d.write("config.toml", "include = [\"bioma-monitors.toml\"]\n\n[[monitor]]\nname = \"HDMI-A-1\"\nvrr = \"off\"\n");
    let c = load(&p).unwrap().config;
    assert_eq!(c.monitors.len(), 2);
    let hdmi = c.monitors.iter().find(|m| m.name == "HDMI-A-1").unwrap();
    assert_eq!(hdmi.position, Some([0, 1440]));
    assert_eq!(hdmi.vrr, Vrr::Off);
    assert_eq!(c.monitors.iter().find(|m| m.name == "DP-1").unwrap().position, Some([0, 0]));
}

#[test]
fn a_monitor_says_its_variable_refresh() {
    let c: Config = toml::from_str("[[monitor]]\nname = \"DP-1\"\nvrr = \"fullscreen\"\n\n[[monitor]]\nname = \"HDMI-A-1\"\n").unwrap();
    assert_eq!(c.monitors[0].vrr, Vrr::Fullscreen);
    assert_eq!(c.monitors[1].vrr, Vrr::Off);
}

/// Bioma's Super+T and Stroma's own Mod+T are one key in a session: the
/// file that binds it has it, and Stroma's own are not copied anywhere.
#[test]
fn super_and_mod_are_one_key_when_a_file_takes_it() {
    let d = Dir::new("supermod");
    let main = d.0.join("config.toml");
    edit::write_included(&main, "bioma-binds.toml", "[keybinds]\n\"Super+T\" = \"spawn bioma-terminal\"\n").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(!text.lines().any(|l| l.starts_with("[keybinds]")), "{text}");
    let c = load(&main).unwrap().config;
    let t: Vec<_> = c.keybinds.iter().filter(|b| b.chord.key == "T").collect();
    assert_eq!(t.len(), 1, "{t:?}");
    assert_eq!(t[0].action, Action::Spawn("bioma-terminal".into()));
}

#[test]
fn the_scratchpad_is_a_lens_unless_frost_is_asked_for() {
    let d = Dir::new("pad-glass");
    let c = load(&d.write("config.toml", "")).unwrap().config;
    assert_eq!(c.scratchpad.glass, PadGlass::Lens);
    let c = load(&d.write("config.toml", "[scratchpad]\nglass = \"frost\"\n")).unwrap().config;
    assert_eq!(c.scratchpad.glass, PadGlass::Frost);
    assert!(load(&d.write("config.toml", "[scratchpad]\nglass = \"marble\"\n")).is_err());
}

#[test]
fn a_background_is_read_and_a_wrong_colour_refused() {
    let d = Dir::new("background");
    let p = d.write("config.toml", "[background]\ncolour = \"#203040\"\nimage = \"~/Pictures/w.jpg\"\nfit = \"contain\"\n");
    let c = load(&p).unwrap().config;
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let got = c.background.colour.unwrap();
    assert!(near(got[0], 32.0 / 255.0) && near(got[1], 48.0 / 255.0) && near(got[2], 64.0 / 255.0) && got[3] == 1.0, "{got:?}");
    assert_eq!(c.background.fit, Fit::Contain);
    let home = std::env::var("HOME").unwrap();
    assert_eq!(c.background.image_path().unwrap(), PathBuf::from(home).join("Pictures/w.jpg"));
    let bad = d.write("bad.toml", "[background]\ncolour = \"blue\"\n");
    let e = load(&bad).err().expect("refused").to_string();
    assert!(e.contains("not a colour"), "{e}");
    assert_eq!(Background::default().image_path(), None);
}

#[test]
fn timing_is_read_with_bioma_s_defaults() {
    let d = Dir::new("timing");
    assert_eq!(Timing::default(), Timing { speed: 1.0, window_open: 250, window_close: 150 });
    let p = d.write("config.toml", "[timing]\nspeed = 1.5\nwindow-close = 120\n");
    let t = load(&p).unwrap().config.timing;
    assert_eq!(t, Timing { speed: 1.5, window_open: 250, window_close: 120 });
}

#[test]
fn gestures_are_actions_as_a_binds_are() {
    let c: Config = toml::from_str("").unwrap();
    assert_eq!(c.gestures.three_finger_tap, Does(Some(Action::ToggleScratchpad)));
    let c: Config = toml::from_str(
        "[gestures]\nthree-finger-tap = \"none\"\nfour-finger-tap = \"toggle-overview\"\nlong-press = false\n[gestures.edges]\ntop = \"toggle-overview\"\n[input.touchpad]\ntap = false\naccel-profile = \"flat\"\n[input.mouse]\naccel-speed = -0.5",
    )
    .unwrap();
    assert_eq!((c.gestures.three_finger_tap, c.gestures.four_finger_tap, c.gestures.long_press), (Does(None), Does(Some(Action::ToggleOverview)), false));
    assert_eq!(c.gestures.edges.get(&Edge::Top), Some(&Does(Some(Action::ToggleOverview))));
    assert!(!c.input.touchpad.tap && c.input.touchpad.natural_scroll);
    assert_eq!((c.input.touchpad.accel_profile, c.input.mouse.accel_speed), (Some(AccelProfile::Flat), Some(-0.5)));
    assert!(toml::from_str::<Config>("[gestures]\nthree-finger-tap = \"fly\"").is_err());
}

/// A preset's zones, nested and sized either way; Stroma's own are there,
/// and one of the same name takes its place; what makes no sense is said.
#[test]
fn presets_are_read() {
    let dir = std::env::temp_dir().join(format!("stroma-presets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.toml");
    let read = |text: &str| {
        std::fs::write(&file, text).unwrap();
        load(&file)
    };
    let c = read("[presets.stage]\nsplit = \"rows\"\nzones = [{ size = \"1080px\", main = true }, { size = 2, zones = [{}, { swaps = true, holds = 1 }] }]\n\n[[room]]\nname = \"game\"\npreset = \"stage\"\n").unwrap().config;
    let p = &c.presets["stage"];
    assert_eq!((p.split, p.zones.len()), (Split::Rows, 2));
    assert_eq!((p.zones[0].size, p.zones[1].size), (ZoneSize::Pixels(1080.0), ZoneSize::Share(2.0)));
    assert_eq!(p.zones[1].zones[1].holds, Some(1));
    assert!(c.presets.contains_key("center-focus") && c.presets.contains_key("beside"));
    for (text, says) in [
        ("[presets.a]\n", "no `zones`"),
        ("[presets.a]\nzones = [{ size = 0 }]\n", "a zone's size"),
        ("[presets.a]\nzones = [{ size = \"wide\" }]\n", "a zone's size"),
        ("[presets.a]\nzones = [{ main = true, zones = [{}] }]\n", "of its own"),
        ("[[room]]\nname = \"a\"\npreset = \"b\"\n", "no preset `b`"),
    ] {
        let e = read(text).unwrap_err();
        assert!(e.contains(says), "{text}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that does not load: the defaults, and the reason, never a
/// panic (the defaults were read from a path that is "not a directory").
#[test]
fn a_wrong_file_gives_the_defaults_and_why() {
    let dir = std::env::temp_dir().join(format!("stroma-config-wrong-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "[layout]\nno-such-key = 1\n").unwrap();
    let (keeper, why) = Keeper::open(path);
    assert!(why.is_some());
    assert_eq!(keeper.config().layout.column, Config::default().layout.column);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_monitors_icc_profile_is_a_file_in_the_home_folder() {
    let d = Dir::new("icc");
    let p = d.write("config.toml", "[[monitor]]\nname = \"DP-1\"\nicc = \"~/.local/share/icc/desk.icc\"\n[[monitor]]\nname = \"DP-2\"\nicc = \"\"\n");
    let c = load(&p).unwrap().config;
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    assert_eq!(c.monitors[0].icc_path().unwrap(), home.join(".local/share/icc/desk.icc"));
    assert_eq!(c.monitors[1].icc_path(), None);
}

/// Tissues are joined by name across the files, the later saying how one
/// is; a pattern that cannot match, or no name, is refused.
#[test]
fn tissues_are_joined_by_name_and_checked() {
    let d = Dir::new("tissues");
    d.write("bioma.toml", "[[tissue]]\nname = \"Code\"\napps = [\"^a$\"]\n[[tissue]]\nname = \"Chat\"\napps = [\"^x$\", \"^y$\"]\n");
    let main = d.write("config.toml", "include = [\"bioma.toml\"]\n[[tissue]]\nname = \"Code\"\napps = [\"^a$\", \"^b\\\\.c$\"]\n");
    let c = crate::load(&main).unwrap().config;
    assert_eq!(c.tissues.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Code", "Chat"]);
    assert_eq!((c.tissues[0].place_of("a"), c.tissues[0].place_of("b.c"), c.tissues[0].place_of("bxc")), (Some(0), Some(1), None));
    let main = d.write("config.toml", "[[tissue]]\nname = \"Code\"\napps = [\"(\"]\n");
    assert!(crate::load(&main).unwrap_err().contains("tissue Code: app"));
    let main = d.write("config.toml", "[[tissue]]\napps = [\"a\"]\n");
    assert!(crate::load(&main).unwrap_err().contains("without a name"));
}

#[test]
fn the_default_configuration_reads_and_floats_a_browsers_sign_in() {
    let d = Dir::new("default");
    let p = d.0.join("stroma/config.toml");
    assert!(write_default(&p).unwrap(), "written where there was none");
    let c = load(&p).unwrap().config;
    assert_eq!(c.layout, Layout::default(), "only shown, not set");
    let floating = |app: &str, title: &str| c.rules.iter().rev().filter(|r| r.matches(app, title, false)).find_map(|r| r.floating);
    for (app, title) in [
        ("zen", "Sign in - Google Accounts — Zen Browser"),
        ("firefox", "Accedi - Account Google — Mozilla Firefox"),
        ("google-chrome", "Log in to your PayPal account - Google Chrome"),
        ("chromium", "Authorize application"),
    ] {
        assert_eq!(floating(app, title), Some(true), "{app}: {title}");
    }
    assert_eq!(floating("zen", "News — Zen Browser"), None);
    assert_eq!(floating("org.gnome.Nautilus", "Sign in"), None, "a browser's only");
    // Its settings shown read too, taken out of their comments.
    let shown: String = DEFAULT_CONFIG.lines().map(|l| l.strip_prefix("# ").filter(|l| l.starts_with('[') || l.contains(" = ")).unwrap_or(l)).collect::<Vec<_>>().join("\n");
    let p2 = d.write("shown.toml", &shown);
    let c2 = load(&p2).unwrap().config;
    assert_eq!((c2.layout.gap, c2.window.opacity_unfocused), (12.0, 0.75));
    // Never over a file that is there.
    std::fs::write(&p, "[layout]\ngap = 4\n").unwrap();
    assert!(!write_default(&p).unwrap());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "[layout]\ngap = 4\n");
}

#[test]
fn a_file_of_biomas_written_before_any_start_comes_with_the_default() {
    let d = Dir::new("before");
    let main = d.0.join("config.toml");
    edit::write_included(&main, "bioma-settings.toml", "[layout]\ngap = 20\n").unwrap();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.contains("include = [\"bioma-settings.toml\"]") && text.contains("floating = true"), "{text}");
    let c = load(&main).unwrap().config;
    assert_eq!(c.layout.gap, 20.0);
    assert_eq!(c.rules.len(), 1);
}
