//! `stroma config`: the configuration's files read and changed from the
//! command line, as Bioma's Settings do it. A running Stroma reads a file
//! again when it is saved, so a change here is in use at once.
//!
//! The file is `--config <file>`, else `STROMA_CONFIG` (which Stroma sets
//! for what it starts), else `$XDG_CONFIG_HOME/stroma/config.toml`.

use std::{io::Read, path::PathBuf};

use stroma_config::edit;

const USAGE: &str = "\
stroma config [--config <file>] <command>

  check                       whether the configuration reads; the problem if not
  get <key>…                  the values in use, a line each: key, tab, JSON
                              (layout.gap, input.keyboard.layout, rule …)
  write <name>                standard input as the file <name> beside config.toml,
                              which includes it; what it sets taken out of config.toml
  binds                       every bind as JSON, in the order they are laid down
  bind <name> <chord> <action> [<title>]
                              a bind in the file <name> beside config.toml
  unbind <file> <chord>       a bind taken out of the file that holds it
  rebind <file> <old> <new>   a bind given another chord where it stands
  actions                     what a key can be bound to whole, a line each

Nothing is written unless the whole configuration still reads with the change.";

pub fn run(args: &[String]) -> i32 {
    let (main, args) = match args {
        [flag, file, rest @ ..] if flag == "--config" => (PathBuf::from(file), rest),
        _ => (std::env::var_os(stroma_ipc::CONFIG_ENV).map(PathBuf::from).unwrap_or_else(stroma_config::default_path), args),
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["check"] => stroma_config::load(&main).map(|_| println!("{}: ok", main.display())),
        ["get", keys @ ..] if !keys.is_empty() => get(&main, keys),
        ["write", name] => {
            let mut text = String::new();
            match std::io::stdin().read_to_string(&mut text) {
                Ok(_) => edit::write_included(&main, name, &text),
                Err(e) => Err(format!("standard input: {e}")),
            }
        }
        ["binds"] => edit::binds(&main).map(|list| println!("{}", serde_json::to_string(&list).expect("binds are JSON"))),
        ["bind", name, chord, action] => edit::bind(&main, name, chord, action, None),
        ["bind", name, chord, action, title] => edit::bind(&main, name, chord, action, Some(title)),
        ["unbind", file, chord] => edit::unbind(&main, file.as_ref(), chord),
        ["rebind", file, old, new] => edit::rebind(&main, file.as_ref(), old, new),
        ["actions"] => {
            for a in stroma_ipc::PICKABLE {
                println!("{a}");
            }
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            // Bare: Bioma shows it as it is.
            eprintln!("{e}");
            1
        }
    }
}

/// Values in use, by dotted path through the configuration as JSON: what
/// the files say over the defaults.
fn get(main: &std::path::Path, keys: &[&str]) -> Result<(), String> {
    let config = stroma_config::load(main)?.config;
    let all = serde_json::to_value(&config).map_err(|e| e.to_string())?;
    for key in keys {
        let mut at = &all;
        for part in key.split('.') {
            at = at.get(part).unwrap_or(&serde_json::Value::Null);
        }
        println!("{key}\t{at}");
    }
    Ok(())
}
