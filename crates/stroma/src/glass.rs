//! Frosted glass: what is drawn under a shape, blurred in the same frame.

use genoma_render::{DrawList, Image, Rect};

/// Frosted glass on `rect` (physical pixels), of what `list` draws there:
/// what Genoma's scene does for a node's own backdrop (genoma-scene,
/// `backdrop`), done by the compositor with its windows under it. `name`
/// tells this glass from the others (its surface and its place there): the
/// renderer keeps its frost by it and makes it again only where what is
/// drawn under it changed.
pub fn backdrop(list: &mut DrawList, viewport: [f32; 2], rect: [f32; 4], radius: f32, sigma: f32, filter: [f32; 8], name: u64) {
    let margin = (sigma * 3.0).ceil();
    let area = [
        (rect[0] - margin).max(0.0).floor(),
        (rect[1] - margin).max(0.0).floor(),
        (rect[0] + rect[2] + margin).min(viewport[0]).ceil(),
        (rect[1] + rect[3] + margin).min(viewport[1]).ceil(),
    ];
    let size = [area[2] - area[0], area[3] - area[1]];
    if size[0] < 1.0 || size[1] < 1.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("stroma glass", name, sigma.to_bits()).hash(&mut h);
        h.finish() | (1 << 63)
    };
    list.groups.push(genoma_render::Group { passes: Vec::new(), key, list: DrawList::default(), bounds: area, sigma, live: true });
    // Its own layer: read once what is under it is drawn.
    list.split();
    list.push_image(Image {
        key,
        pixels: Default::default(),
        width: size[0] as u32,
        height: size[1] as u32,
        origin: [rect[0], rect[1]],
        size: [rect[2], rect[3]],
        uv: [(rect[0] - area[0]) / size[0], (rect[1] - area[1]) / size[1], (rect[0] + rect[2] - area[0]) / size[0], (rect[1] + rect[3] - area[1]) / size[1]],
        radius,
        alpha: 1.0,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter,
        mask: None,
        blend: 0,
    });
}
