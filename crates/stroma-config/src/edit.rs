//! Changes to the configuration's files, made as a person would make them:
//! the text kept as written (comments, order, spacing), nothing written
//! unless the whole configuration still reads with the change, and every
//! file replaced at once, never half-written.
//!
//! Bioma's Settings make them through `stroma config`. Each of its pages
//! writes a whole file of its own beside config.toml ([`write_included`]),
//! which config.toml is made to include, and what that file sets is taken
//! out of config.toml, which would otherwise win over it. The keybinds page
//! also rewrites a bind where it stands, in whatever file holds it
//! ([`rebind`], [`unbind`]).

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

use serde::Serialize;
use toml_edit::{Array, DocumentMut, Item, Key, Table, TableLike, Value};

use crate::{Chord, DEFAULT_KEYBINDS, LISTS, UNBOUND, load_with, same_chord};

/// What a file starts with when a change is the first thing written in it.
/// The texts a change would leave, by path, laid over what the disk has.
struct Pending {
    main: PathBuf,
    texts: HashMap<PathBuf, String>,
    order: Vec<PathBuf>,
}

impl Pending {
    fn new(main: &Path) -> Pending {
        Pending { main: main.to_owned(), texts: HashMap::new(), order: Vec::new() }
    }

    fn text(&self, path: &Path) -> io::Result<String> {
        match self.texts.get(path) {
            Some(t) => Ok(t.clone()),
            None => std::fs::read_to_string(path),
        }
    }

    /// A file as a document; one that is not there yet is an empty one.
    fn doc(&self, path: &Path) -> Result<Option<DocumentMut>, String> {
        match self.text(path) {
            Ok(t) => t.parse().map(Some).map_err(|e: toml_edit::TomlError| format!("{}: {}", path.display(), e.to_string().trim())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn set(&mut self, path: &Path, text: String) {
        if !self.order.iter().any(|p| p == path) {
            self.order.push(path.to_owned());
        }
        self.texts.insert(path.to_owned(), text);
    }

    /// Every file of the configuration, each after what it includes: the
    /// order the loader lays them down in.
    fn walk(&self) -> Result<Vec<(PathBuf, DocumentMut)>, String> {
        fn go(p: &Pending, path: &Path, depth: usize, out: &mut Vec<(PathBuf, DocumentMut)>) -> Result<(), String> {
            if depth > crate::DEEPEST {
                return Err(format!("{}: included too deep (a file including itself?)", path.display()));
            }
            let Some(doc) = p.doc(path)? else { return Ok(()) };
            let dir = path.parent().unwrap_or(Path::new("."));
            if let Some(list) = doc.get("include").and_then(Item::as_array) {
                for name in list.iter().filter_map(Value::as_str) {
                    go(p, &dir.join(name), depth + 1, out)?;
                }
            }
            out.push((path.to_owned(), doc));
            Ok(())
        }
        let mut out = Vec::new();
        go(self, &self.main, 0, &mut out)?;
        Ok(out)
    }

    /// The configuration as the change would leave it, read as Stroma reads it.
    fn check(&self) -> Result<(), String> {
        load_with(&self.main, &|p| self.text(p)).map(|_| ())
    }

    /// Each file changed written, those included first, the main one last:
    /// Stroma, which reads again on each, sees no include of a missing file.
    fn commit(self) -> Result<(), String> {
        let mut order = self.order;
        order.sort_by_key(|p| *p == self.main);
        for path in order {
            let text = &self.texts[&path];
            if std::fs::read_to_string(&path).ok().as_ref() == Some(text) {
                continue;
            }
            write_atomic(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    }
}

/// `text` written over `path` (over the file a link points to) by a rename:
/// whoever reads it sees the old file or the new, never half of one.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let dir = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.new", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A file Bioma may name: a TOML file beside the main one.
fn beside(main: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') || !name.ends_with(".toml") {
        return Err(format!("`{name}` is not a file's name beside config.toml (a name ending in .toml)"));
    }
    let main_name = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name == main_name {
        return Err(format!("`{name}` is the main file"));
    }
    Ok(main.parent().unwrap_or(Path::new(".")).join(name))
}

/// `name` in the main document's `include` list, at its end, once.
fn include(doc: &mut DocumentMut, name: &str) -> Result<(), String> {
    if !doc.contains_key("include") {
        // A line of its own above the tables, a blank line before the first.
        let first = doc.iter().filter_map(|(k, i)| Some((k.to_owned(), i.as_table()?.position()?))).min_by_key(|(_, p)| *p);
        if let Some((k, _)) = first
            && let Some(t) = doc.get_mut(&k).and_then(Item::as_table_mut)
        {
            let prefix = t.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_owned();
            if !prefix.starts_with('\n') {
                t.decor_mut().set_prefix(format!("\n{prefix}"));
            }
        }
    }
    let item = doc.entry("include").or_insert(Item::Value(Value::Array(Array::new())));
    let Some(list) = item.as_array_mut() else {
        return Err("`include` in config.toml is not a list of files".into());
    };
    if !list.iter().any(|v| v.as_str() == Some(name)) {
        list.push(name);
    }
    Ok(())
}

/// The binds `taken` matches, taken out of `table` but left as comments
/// where they stood, saying which file has the key now: a person's bind is
/// not lost without a word.
fn comment_out(table: &mut Table, taken: impl Fn(&str) -> bool, by: &str) {
    let keys: Vec<Key> = table.iter().filter_map(|(c, _)| table.key(c).cloned()).collect();
    let mut said = String::new();
    let mut kept: Vec<(Key, Item)> = Vec::new();
    for k in keys {
        let item = table.remove(k.get()).expect("a key just listed");
        let prefix = k.leaf_decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_owned();
        if taken(k.get()) {
            let value = item.as_value().map(|v| v.clone().decorated("", "").to_string()).unwrap_or_default();
            said.push_str(&prefix);
            said.push_str(&format!("# {} = {value}  # the key is {by}'s now\n", k.display_repr()));
            continue;
        }
        let k = if said.is_empty() {
            k
        } else {
            let suffix = k.leaf_decor().suffix().and_then(|s| s.as_str()).unwrap_or("").to_owned();
            k.with_leaf_decor(toml_edit::Decor::new(format!("{}{prefix}", std::mem::take(&mut said)), suffix))
        };
        kept.push((k, item));
    }
    // What stood last goes over the first kept, or under the header.
    if !said.is_empty() {
        match kept.first_mut() {
            Some((k, _)) => {
                let prefix = k.leaf_decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_owned();
                let suffix = k.leaf_decor().suffix().and_then(|s| s.as_str()).unwrap_or("").to_owned();
                *k = k.clone().with_leaf_decor(toml_edit::Decor::new(format!("{said}{prefix}"), suffix));
            }
            None => table.decor_mut().set_suffix(format!("\n{}", said.trim_end())),
        }
    }
    for (k, item) in kept {
        table.insert_formatted(&k, item);
    }
}

/// What `over` (the file `by`) sets, taken out of `base`, which would win
/// over it: plain values key by key, binds by chord (left as comments).
/// Lists are joined, not replaced, so they stay.
fn take_out(base: &mut dyn TableLike, over: &dyn TableLike, top: bool, by: &str) {
    for (k, item) in over.iter() {
        if top && (k == "include" || LISTS.contains(&k)) {
            continue;
        }
        let chords = top && k == "keybinds";
        let Some(mine) = base.get_mut(k) else { continue };
        if chords
            && let (Some(mine), Some(theirs)) = (mine.as_table_mut(), item.as_table_like())
        {
            comment_out(mine, |c| theirs.iter().any(|(t, _)| same_chord(c, t)), by);
            continue;
        }
        match (mine.as_table_like_mut(), item.as_table_like()) {
            (Some(mine), Some(theirs)) if chords => {
                let gone: Vec<String> =
                    mine.iter().map(|(c, _)| c.to_owned()).filter(|c| theirs.iter().any(|(t, _)| same_chord(c, t))).collect();
                for c in gone {
                    mine.remove(&c);
                }
            }
            (Some(mine), Some(theirs)) => {
                take_out(mine, theirs, false, by);
                if mine.is_empty() {
                    base.remove(k);
                }
            }
            _ => {
                base.remove(k);
            }
        }
    }
}

/// `text` written as the file `name` beside the main one, `main` made to
/// include it and what it sets taken out of `main`. Nothing is written if
/// the configuration would not read.
pub fn write_included(main: &Path, name: &str, text: &str) -> Result<(), String> {
    let path = beside(main, name)?;
    let theirs: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| format!("{name}: {}", e.to_string().trim()))?;
    if theirs.contains_key("include") {
        return Err(format!("{name}: a file of Bioma's includes nothing"));
    }
    let mut p = Pending::new(main);
    let mut doc = main_doc(&p)?;
    include(&mut doc, name)?;
    take_out(doc.as_table_mut(), theirs.as_table(), true, name);
    p.set(&path, text.to_owned());
    p.set(main, doc.to_string());
    p.check()?;
    p.commit()
}

/// One bind as a file holds it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct BindLine {
    /// The file it is written in; empty for Stroma's own, in use because no
    /// file binds its key.
    pub file: String,
    pub chord: String,
    pub action: String,
    /// The comment at the end of its line, if there is one.
    pub title: Option<String>,
}

/// The binds of `[keybinds]`, in the order Stroma lays them down: its own
/// whose key no file binds, then a file's after those of the files it
/// includes, so of two binds of one chord the later wins. A key taken away
/// (`"none"`) is not listed.
pub fn binds(main: &Path) -> Result<Vec<BindLine>, String> {
    let p = Pending::new(main);
    let mut out = Vec::new();
    let mut theirs: Vec<String> = Vec::new();
    for (path, doc) in p.walk()? {
        let Some(table) = doc.get("keybinds").and_then(Item::as_table_like) else { continue };
        for (chord, item) in table.iter() {
            theirs.push(chord.to_owned());
            let Some(v) = item.as_value() else { continue };
            let title = v.decor().suffix().and_then(|s| s.as_str()).and_then(|s| s.trim().strip_prefix('#')).map(|s| s.trim().to_owned());
            // A plain action, or a table's `action`.
            let action = v.as_str().or_else(|| v.as_inline_table().and_then(|t| t.get("action")).and_then(Value::as_str));
            if action == Some(UNBOUND) {
                continue;
            }
            out.push(BindLine {
                file: path.display().to_string(),
                chord: chord.to_owned(),
                action: action.unwrap_or_default().to_owned(),
                title: title.filter(|t| !t.is_empty()),
            });
        }
    }
    // None of Stroma's own where a file says `own-keys = false`.
    let wanted = crate::load(main).map_or(true, |l| l.own_keys);
    let own = own_keys().into_iter().filter(|(c, _)| wanted && !theirs.iter().any(|t| same_chord(c, t)));
    let own: Vec<BindLine> = own.map(|(chord, action)| BindLine { file: String::new(), chord, action, title: None }).collect();
    Ok(own.into_iter().chain(out).collect())
}

/// `chord` bound to `action` in the file `name` beside the main one (made
/// and included if it is not yet), `title` the comment at its end; the same
/// chord taken out of the main file.
pub fn bind(main: &Path, name: &str, chord: &str, action: &str, title: Option<&str>) -> Result<(), String> {
    chord.parse::<Chord>()?;
    action.parse::<crate::Action>()?;
    let path = beside(main, name)?;
    let p = Pending::new(main);
    let mut doc = p.doc(&path)?.unwrap_or_default();
    let table = doc.entry("keybinds").or_insert(Item::Table(Table::new()));
    let Some(table) = table.as_table_like_mut() else { return Err(format!("{name}: `keybinds` is not a table")) };
    let gone: Vec<String> = table.iter().map(|(c, _)| c.to_owned()).filter(|c| same_chord(c, chord)).collect();
    for c in gone {
        table.remove(&c);
    }
    let mut v = Value::from(action);
    if let Some(t) = title.map(|t| t.replace('\n', " ")).filter(|t| !t.trim().is_empty()) {
        v.decor_mut().set_suffix(format!(" # {}", t.trim()));
    }
    table.insert(chord, Item::Value(v));
    write_included(main, name, &doc.to_string())
}

/// Stroma's own keys, chord and action, in their order.
fn own_keys() -> Vec<(String, String)> {
    let doc: DocumentMut = DEFAULT_KEYBINDS.parse().expect("the default keybinds are TOML");
    doc.iter().map(|(c, i)| (c.to_owned(), i.as_str().unwrap_or_default().to_owned())).collect()
}

/// One of Stroma's own keys changed: in the main file's `[keybinds]` the
/// key `old` taken away (`"none"`) and, if `new` is given, that key bound
/// to what `old` did. A file binding `old` already, or none of Stroma's
/// keys being `old`, is a mistake.
fn change_own(main: &Path, old: &str, new: Option<&str>) -> Result<(), String> {
    let Some((_, action)) = own_keys().into_iter().find(|(c, _)| same_chord(c, old)) else {
        return Err(format!("{old} is not one of Stroma's own keys"));
    };
    let mut p = Pending::new(main);
    if p.walk()?.iter().any(|(_, d)| d.get("keybinds").and_then(Item::as_table_like).is_some_and(|t| t.iter().any(|(c, _)| same_chord(c, old)))) {
        return Err(format!("{old} is bound in a file: Stroma's own key is not in use"));
    }
    let mut doc = main_doc(&p)?;
    let table = doc.entry("keybinds").or_insert(Item::Table(Table::new()));
    let Some(table) = table.as_table_like_mut() else { return Err("config.toml: `keybinds` is not a table".into()) };
    table.insert(old, Item::Value(Value::from(UNBOUND)));
    if let Some(new) = new {
        let gone: Vec<String> = table.iter().map(|(c, _)| c.to_owned()).filter(|c| same_chord(c, new)).collect();
        for c in gone {
            table.remove(&c);
        }
        table.insert(new, Item::Value(Value::from(action)));
    }
    let main = p.main.clone();
    p.set(&main, doc.to_string());
    p.check()?;
    p.commit()
}

/// The main file, as it is or as it starts.
fn main_doc(p: &Pending) -> Result<DocumentMut, String> {
    // None yet (Bioma installed before Stroma's first start): the one a
    // first start would write.
    Ok(p.doc(&p.main)?.unwrap_or_else(|| crate::DEFAULT_CONFIG.parse().expect("the default configuration is TOML")))
}

/// The file of the configuration a bind is in, by its path, and that path.
/// (An empty path, Stroma's own keys, is changed by `change_own`.)
fn holding(p: &Pending, file: &Path) -> Result<(PathBuf, DocumentMut), String> {
    p.walk()?
        .into_iter()
        .find(|(path, _)| path == file)
        .ok_or_else(|| format!("{} is not a file of this configuration", file.display()))
}

fn binds_of<'a>(doc: &'a mut DocumentMut, file: &Path) -> Result<&'a mut Table, String> {
    doc.get_mut("keybinds")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| format!("{}: no [keybinds] table", file.display()))
}

/// The bind of `chord` taken out of `file`, where it stands.
pub fn unbind(main: &Path, file: &Path, chord: &str) -> Result<(), String> {
    if file.as_os_str().is_empty() {
        return change_own(main, chord, None);
    }
    let mut p = Pending::new(main);
    let (file, mut doc) = holding(&p, file)?;
    let table = binds_of(&mut doc, &file)?;
    let Some(key) = table.iter().map(|(c, _)| c.to_owned()).find(|c| same_chord(c, chord)) else {
        return Err(format!("{}: nothing bound to {chord}", file.display()));
    };
    table.remove(&key);
    p.set(&file, doc.to_string());
    p.check()?;
    p.commit()
}

/// The bind of `old` given the chord `new`, in its place in `file`, its
/// action and comment kept.
pub fn rebind(main: &Path, file: &Path, old: &str, new: &str) -> Result<(), String> {
    new.parse::<Chord>()?;
    if file.as_os_str().is_empty() {
        return change_own(main, old, Some(new));
    }
    let mut p = Pending::new(main);
    let (file, mut doc) = holding(&p, file)?;
    let table = binds_of(&mut doc, &file)?;
    if !table.iter().any(|(c, _)| same_chord(c, old)) {
        return Err(format!("{}: nothing bound to {old}", file.display()));
    }
    // A table's order is its keys': taken out and put back, one renamed.
    let keys: Vec<Key> = table.iter().filter_map(|(c, _)| table.key(c).cloned()).collect();
    let mut items: Vec<(Key, Item, bool)> = Vec::new();
    for k in keys {
        let item = table.remove(k.get()).expect("a key just listed");
        let renamed = same_chord(k.get(), old);
        let k = if renamed { Key::new(new).with_leaf_decor(k.leaf_decor().clone()) } else { k };
        items.push((k, item, renamed));
    }
    for (k, item, renamed) in items {
        // One already bound to the new chord in this file gives way.
        if !renamed && same_chord(k.get(), new) {
            continue;
        }
        table.insert_formatted(&k, item);
    }
    p.set(&file, doc.to_string());
    // The new chord taken away (`"none"`) in another file: that line, laid
    // over this one, would leave the key dead.
    for (path, mut doc) in p.walk()? {
        if path == file {
            continue;
        }
        let Some(table) = doc.get_mut("keybinds").and_then(Item::as_table_like_mut) else { continue };
        let gone: Vec<String> = table.iter().filter(|(c, i)| i.as_str() == Some(UNBOUND) && same_chord(c, new)).map(|(c, _)| c.to_owned()).collect();
        if gone.is_empty() {
            continue;
        }
        for c in gone {
            table.remove(&c);
        }
        p.set(&path, doc.to_string());
    }
    p.check()?;
    p.commit()
}
