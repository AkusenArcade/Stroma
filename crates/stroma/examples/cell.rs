//! The scene protocol's trial (docs/scene-protocol.md, step 2): a cell
//! built with Genoma, its draw list sent to a running Stroma, which draws
//! it over its windows with their frost under its glass.
//!
//!   cargo run --example cell -- <stroma-scene socket> [x y] [seconds]
//!
//! The text changes every second, so lists keep coming and texts are shaped
//! again only when they change.

use std::{
    io::Write,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use genoma_render::{cosmic_text::FontSystem, wire::Encoder};
use genoma_scene::{Blur, Kind, Role, Scene, Value, schema::Prop};

fn message(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let socket = args.first().expect("the stroma-scene socket");
    let x: f32 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(120.0);
    let y: f32 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(80.0);
    let seconds: u64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(30);
    let mut stream = UnixStream::connect(socket).expect("a Stroma listening");

    let fonts = Arc::new(Mutex::new(FontSystem::new()));
    let mut scene = Scene::new(fonts);
    let set = |s: &mut Scene, n, p, v| {
        s.set(n, p, v, None).expect("a property the node takes");
    };
    let root = scene.root();
    let cell = scene.create(Kind::Capsule, Role::None);
    scene.append(root, cell);
    set(&mut scene, cell, Prop::Overlay, Value::Bool(true));
    set(&mut scene, cell, Prop::Attach, Value::Text("corner".into()));
    set(&mut scene, cell, Prop::Width, Value::Number(400.0));
    set(&mut scene, cell, Prop::Height, Value::Number(96.0));
    set(&mut scene, cell, Prop::Radius, Value::Number(28.0));
    // Bioma's glass: a thin fill, the lit rim, and the compositor's frost.
    set(&mut scene, cell, Prop::Fill, Value::Color([0.13, 0.145, 0.19, 0.35]));
    set(&mut scene, cell, Prop::RimTop, Value::Color([0.62, 0.68, 0.88, 1.0]));
    set(&mut scene, cell, Prop::RimBottom, Value::Color([0.24, 0.27, 0.40, 1.0]));
    set(&mut scene, cell, Prop::Blur, Value::Bool(true));
    let words = scene.create(Kind::Text, Role::None);
    scene.append(cell, words);
    set(&mut scene, words, Prop::FontSize, Value::Number(19.0));
    set(&mut scene, words, Prop::Color, Value::Color([0.92, 0.93, 0.97, 1.0]));

    let mut encoder = Encoder::default();
    let start = Instant::now();
    let mut sent = (0usize, 0usize);
    while start.elapsed().as_secs() < seconds {
        set(&mut scene, words, Prop::Text, Value::Text(format!("a Bioma cell, drawn by Stroma · {} s", start.elapsed().as_secs())));
        scene.layout(Some(420.0), Some(110.0));
        let list = scene.draw_list(1.0);
        let blurs: Vec<[f32; 5]> = scene
            .blur_shapes()
            .iter()
            .filter_map(|b| match b {
                Blur::Rounded(r) => Some(*r),
                _ => None,
            })
            .collect();
        let (bytes, resources) = encoder.encode(&list);
        let mut out = Vec::new();
        for r in resources {
            let mut body = vec![r.kind as u8];
            body.extend_from_slice(&r.key.to_le_bytes());
            body.extend_from_slice(&r.bytes);
            message(&mut out, 1, &body);
        }
        let mut body = Vec::new();
        for v in [x, y] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&(blurs.len() as u32).to_le_bytes());
        for b in &blurs {
            for v in b {
                body.extend_from_slice(&v.to_le_bytes());
            }
        }
        body.extend_from_slice(&bytes);
        message(&mut out, 2, &body);
        stream.write_all(&out).expect("Stroma still there");
        sent = (sent.0 + 1, sent.1 + out.len());
        std::thread::sleep(Duration::from_secs(1));
    }
    println!("{} lists, {} bytes in all", sent.0, sent.1);
}
