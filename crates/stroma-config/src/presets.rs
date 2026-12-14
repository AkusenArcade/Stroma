//! Presets: a room divided into zones, by name (`[presets.NAME]`), given
//! to a room by its declaration (`preset = "NAME"`) or a key
//! (`room-preset NAME`).
//!
//! ```toml
//! [presets.work]
//! split = "columns"          # side by side; "rows", one over the other
//! zones = [
//!     { size = 0.7, layout = "dwindle", main = true },
//!     { size = 0.3, axis = "vertical" },
//! ]
//! ```
//!
//! A size is a share of what the sized ones leave, or pixels of the
//! monitor for the window in it (`"1920px"`). A zone with `zones` of its
//! own is a split of them. Stroma has some of its own ([`built_in`]), which
//! a preset of the same name takes the place of.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Axis, RoomLayout};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Preset {
    pub split: Split,
    pub zones: Vec<ZoneDecl>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Split {
    /// Side by side.
    #[default]
    Columns,
    /// One over the other.
    Rows,
}

impl Split {
    fn is_columns(&self) -> bool {
        *self == Split::Columns
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ZoneDecl {
    pub size: ZoneSize,
    /// The room's, unless said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<RoomLayout>,
    /// The way its strip scrolls: the monitor's, unless said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    /// A new column's width in it, as a share of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<f64>,
    /// No more windows than this: the next go to the other zones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holds: Option<usize>,
    /// A window of it that takes the focus, by a key or a press, changes
    /// places with the main zone's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub swaps: bool,
    /// Where the windows are as the preset is given; the first, unless
    /// one says so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub main: bool,
    #[serde(skip_serializing_if = "Split::is_columns")]
    pub split: Split,
    /// Its own zones, when it is a split.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<ZoneDecl>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoneSize {
    Share(f64),
    Pixels(f64),
}

impl Default for ZoneSize {
    fn default() -> ZoneSize {
        ZoneSize::Share(1.0)
    }
}

impl Serialize for ZoneSize {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            ZoneSize::Share(v) => s.serialize_f64(*v),
            ZoneSize::Pixels(v) => s.serialize_str(&format!("{v}px")),
        }
    }
}

impl<'de> Deserialize<'de> for ZoneSize {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<ZoneSize, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(f64),
            Text(String),
        }
        let wrong = || serde::de::Error::custom("a zone's size is a share, as 0.7, or pixels, as \"1920px\"");
        match Written::deserialize(d).map_err(|_| wrong())? {
            Written::Number(v) if v > 0.0 && v.is_finite() => Ok(ZoneSize::Share(v)),
            Written::Text(t) => t.trim().strip_suffix("px").and_then(|n| n.trim().parse::<f64>().ok()).filter(|v| *v > 0.0 && v.is_finite()).map(ZoneSize::Pixels).ok_or_else(wrong),
            Written::Number(_) => Err(wrong()),
        }
    }
}

/// Stroma's own presets, by name.
pub fn built_in() -> BTreeMap<String, Preset> {
    let strip = |size: f64| ZoneDecl { size: ZoneSize::Share(size), layout: Some(RoomLayout::Scrolling), axis: Some(Axis::Vertical), ..ZoneDecl::default() };
    let wing = || ZoneDecl { swaps: true, ..strip(0.22) };
    let one = |size: ZoneSize| ZoneDecl { size, layout: Some(RoomLayout::Monocle), main: true, ..ZoneDecl::default() };
    [
        // A room and a narrow strip that scrolls down beside it.
        ("beside", vec![ZoneDecl { size: ZoneSize::Share(0.7), main: true, ..ZoneDecl::default() }, strip(0.3)]),
        // One window in the middle, the others in two wings: one of them
        // chosen changes places with it.
        ("center-focus", vec![wing(), ZoneDecl { holds: Some(1), ..one(ZoneSize::Share(0.56)) }, wing()]),
        // The work, and beside it a strip of live thumbnails to look at
        // while working: the one under the pointer grows, a press brings it
        // into the work.
        ("reference", vec![ZoneDecl { size: ZoneSize::Share(0.82), main: true, ..ZoneDecl::default() }, ZoneDecl { size: ZoneSize::Share(0.18), layout: Some(RoomLayout::Reference), ..ZoneDecl::default() }]),
        // One window 1920 by 1080 pixels, whatever the screen, the others
        // under it and beside it.
        (
            "stage",
            vec![
                ZoneDecl {
                    size: ZoneSize::Pixels(1920.0),
                    split: Split::Rows,
                    zones: vec![ZoneDecl { holds: Some(1), ..one(ZoneSize::Pixels(1080.0)) }, ZoneDecl { layout: Some(RoomLayout::Scrolling), ..ZoneDecl::default() }],
                    ..ZoneDecl::default()
                },
                strip(1.0),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, zones)| (name.to_owned(), Preset { split: Split::Columns, zones }))
    .collect()
}

/// The file beside config.toml that presets saved by name are written in.
pub const FILE: &str = "presets.toml";

/// Whether a preset may be given this name: a key of `[presets]`, and
/// none of the words `room-preset` has.
pub fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !["none", "next", "prev"].contains(&name)
}

/// A preset saved by name, in [`FILE`] beside the main file, which comes
/// to include it; one of this name there, or in the main file, gives way.
pub fn save(main: &std::path::Path, name: &str, preset: &Preset) -> Result<(), String> {
    if !is_name(name) {
        return Err(format!("`{name}`: a preset's name has letters, figures, - and _, and is not none, next or prev"));
    }
    #[derive(Default, Deserialize, Serialize)]
    struct Saved {
        #[serde(default)]
        presets: BTreeMap<String, Preset>,
    }
    let file = main.with_file_name(FILE);
    let mut saved: Saved = match std::fs::read_to_string(&file) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {}", file.display(), e.to_string().trim()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    saved.presets.insert(name.to_owned(), preset.clone());
    let text = format!("# Rooms' divisions saved by name (`save-preset`).\n{}", toml::to_string(&saved).map_err(|e| e.to_string())?);
    crate::edit::write_included(main, FILE, &text)
}

/// What is wrong with a preset, if anything.
pub(crate) fn wrong(p: &Preset) -> Option<String> {
    fn zone(z: &ZoneDecl, depth: usize) -> Option<String> {
        if depth > 4 {
            return Some("its zones are split too many times".into());
        }
        if !z.zones.is_empty() && (z.layout.is_some() || z.axis.is_some() || z.column.is_some() || z.holds.is_some() || z.swaps || z.main) {
            return Some("a zone with `zones` of its own has nothing but its `size` and its `split`".into());
        }
        if z.holds == Some(0) {
            return Some("a zone that `holds` 0 windows".into());
        }
        z.zones.iter().find_map(|z| zone(z, depth + 1))
    }
    if p.zones.is_empty() {
        return Some("it has no `zones`".into());
    }
    p.zones.iter().find_map(|z| zone(z, 1))
}
