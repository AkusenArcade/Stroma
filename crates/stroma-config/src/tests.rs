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
    // Bioma's other bind stays; the defaults are not added once any file binds.
    assert_eq!(c.keybinds.len(), 2);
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
fn rooms_and_rules_read_and_match() {
    let dir = std::env::temp_dir().join(format!("stroma-config-rules-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("config.toml");
    std::fs::write(&f, "[[room]]\nname = \"web\"\n\n[[rule]]\napp-id = \"^firefox$\"\nroom = \"web\"\n\n[[rule]]\ntitle = \"Picture-in-Picture\"\nfloating = true\nsize = [480, 270]\n").unwrap();
    let c = crate::load(&f).unwrap().config;
    assert_eq!(c.rooms[0].name, "web");
    assert!(c.rules[0].matches("firefox", "anything") && !c.rules[0].matches("firefox-esr", ""));
    assert!(c.rules[1].matches("firefox", "Picture-in-Picture") && c.rules[1].floating == Some(true));
    // Mistakes are said, the file refused as a whole.
    std::fs::write(&f, "[[rule]]\napp-id = \"(\"\n").unwrap();
    assert!(crate::load(&f).unwrap_err().contains("rule 1: app-id"));
    std::fs::write(&f, "[[rule]]\nroom = \"nowhere\"\n").unwrap();
    assert!(crate::load(&f).unwrap_err().contains("no room `nowhere`"));
    let _ = std::fs::remove_dir_all(&dir);
}
