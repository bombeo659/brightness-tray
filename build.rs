use std::path::PathBuf;

fn draw_badge(pixmap: &mut resvg::tiny_skia::Pixmap, size: u32) {
    let s = size as f32;
    let inset = if size >= 32 { 1.0 } else { 0.0 };
    let left = inset;
    let top = inset;
    let right = s - inset;
    let bottom = s - inset;
    let half_w = (right - left) * 0.5;
    let half_h = (bottom - top) * 0.5;
    let r = (right - left) * 0.22;
    let cx = s * 0.5;
    let cy = s * 0.5;
    let inner_w = (half_w - r).max(0.0);
    let inner_h = (half_h - r).max(0.0);
    let border_w = (s / 32.0).clamp(1.0, 2.5);

    let data = pixmap.data_mut();
    for y in 0..size {
        let py = y as f32 + 0.5;
        let dy = (py - cy).abs() - inner_h;
        for x in 0..size {
            let px = x as f32 + 0.5;
            let dx = (px - cx).abs() - inner_w;
            let sdf = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let alpha = (0.5 - sdf).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let border_t = ((sdf + border_w) / 1.0).clamp(0.0, 1.0);
            let fill_c = 32.0f32; // #202020
            let border_c = 66.0f32; // #424242
            let rgb = fill_c * (1.0 - border_t) + border_c * border_t;
            let premul = (rgb * alpha).round() as u8;
            let a_u8 = (alpha * 255.0).round() as u8;
            let idx = ((y * size + x) * 4) as usize;
            data[idx] = premul;
            data[idx + 1] = premul;
            data[idx + 2] = premul;
            data[idx + 3] = a_u8;
        }
    }
}

fn render_png_frames(svg_text: &str, sizes: &[u32]) -> Vec<(u32, Vec<u8>)> {
    let recolored = svg_text.replace("#000000", "#FFFFFF");
    let tree = resvg::usvg::Tree::from_str(&recolored, &resvg::usvg::Options::default())
        .expect("parse src/brightness.svg");
    let svg_size = tree.size();

    sizes
        .iter()
        .map(|&sz| {
            let mut pixmap = resvg::tiny_skia::Pixmap::new(sz, sz).expect("create pixmap");
            draw_badge(&mut pixmap, sz);

            let target = sz as f32 * 0.66;
            let scale = target / svg_size.width().max(svg_size.height());
            let ox = (sz as f32 - svg_size.width() * scale) * 0.5;
            let oy = (sz as f32 - svg_size.height() * scale) * 0.5;
            let transform =
                resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(ox, oy);
            resvg::render(&tree, transform, &mut pixmap.as_mut());

            let png = pixmap.encode_png().expect("encode png frame");
            (sz, png)
        })
        .collect()
}

fn pack_ico(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = frames.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header (6 bytes)
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6 + frames.len() * 16;
    for (sz, png) in frames {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // color palette
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }

    for (_, png) in frames {
        out.extend_from_slice(png);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/brightness.svg");

    #[cfg(windows)]
    {
        let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let svg_path = manifest_dir.join("src").join("brightness.svg");
        let svg_text = std::fs::read_to_string(&svg_path).expect("read src/brightness.svg");

        let sizes = [16u32, 24, 32, 48, 64, 256];
        let frames = render_png_frames(&svg_text, &sizes);
        let ico_bytes = pack_ico(&frames);

        let ico_path = out_dir.join("app.ico");
        std::fs::write(&ico_path, ico_bytes).expect("write app.ico");

        let rc_path = out_dir.join("app.rc");
        std::fs::write(&rc_path, "1 ICON \"app.ico\"\n").expect("write app.rc");

        embed_resource::compile(&rc_path, embed_resource::NONE)
            .manifest_optional()
            .expect("embed icon resource");
    }
}
