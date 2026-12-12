//! GPU smoke tests for the new texture/decal paths.
//!
//! These run on whatever adapter `wgpu` finds; on a machine without one they
//! return early instead of failing, so `cargo test` stays useful offline.

use rbx_core::{Part, Scene, Vector3};
use rbx_render::{Camera, LightingState, ViewportRenderer};

fn renderer() -> Option<ViewportRenderer> {
    ViewportRenderer::new(320, 240).ok()
}

/// Per-pixel luma of an RGBA frame.
fn luma_values(rgba: &[u8]) -> Vec<f32> {
    rgba
        .chunks_exact(4)
        .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
        .collect()
}

fn spread(lumas: &[f32]) -> f32 {
    let n = lumas.len().max(1) as f32;
    let mean = lumas.iter().sum::<f32>() / n;
    (lumas.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / n).sqrt()
}

fn centre_pixel(rgba: &[u8], w: usize, h: usize) -> [u8; 4] {
    let x = w / 2;
    let y = h / 2;
    let i = (y * w + x) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn cached_roblox_material_map_is_used() {
    let Some(mut renderer) = renderer() else { return };
    let dir = std::env::temp_dir().join(format!("rustblox-material-map-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create material cache");
    let texture_id = rbx_render::materials::color_texture_id("Grass").expect("Grass map id");
    let path = dir.join(format!("{texture_id}.png"));
    let mut img = image::RgbaImage::new(8, 8);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let value = if (x + y) % 2 == 0 { 245 } else { 20 };
        *pixel = image::Rgba([value, value, value, 255]);
    }
    img.save(&path).expect("write cached material map");

    let mut part = Part::default();
    part.name = "Grass slab".to_string();
    part.size = Vector3::new(40.0, 1.0, 40.0);
    part.color = [1.0, 1.0, 1.0];
    part.material = "Grass".to_string();
    let mut scene = Scene::default();
    scene.parts = vec![part];
    renderer.upload_scene(&scene);

    let mut camera = Camera::default();
    camera.focus = glam::Vec3::ZERO;
    camera.pitch = 1.35;
    camera.distance = 26.0;
    let lighting = LightingState::default();
    let without_map = renderer.render_to_rgba(&camera, &lighting).expect("baseline render");
    renderer.set_material_textures_dir(Some(dir.clone()));
    let with_map = renderer.render_to_rgba(&camera, &lighting).expect("textured render");

    // The map only changes the pixels it covers, so use those as the surface
    // mask. Comparing spread inside the mask isolates texture detail from the
    // slab/background contrast and from the map's overall brightness.
    let before = luma_values(&without_map);
    let after = luma_values(&with_map);
    let mut surface_before = Vec::new();
    let mut surface_after = Vec::new();
    for (a, b) in before.iter().zip(after.iter()) {
        if (a - b).abs() > 1.0 {
            surface_before.push(*a);
            surface_after.push(*b);
        }
    }
    assert!(
        surface_before.len() > 10_000,
        "cached material map should cover a large surface, only {} px changed",
        surface_before.len()
    );
    let baseline_spread = spread(&surface_before);
    let mapped_spread = spread(&surface_after);
    assert!(
        mapped_spread > baseline_spread + 2.0,
        "cached Roblox material map should add texture detail: surface spread {baseline_spread:.3}, mapped {mapped_spread:.3}"
    );
    std::fs::remove_dir_all(dir).expect("remove material cache");
}

#[test]
fn decal_image_reaches_the_surface() {
    let Some(mut renderer) = renderer() else { return };
    // A solid red 8x8 PNG stands in for a Toolbox Image asset.
    let path = std::env::temp_dir().join("rustblox-decal-test.png");
    let mut img = image::RgbaImage::new(8, 8);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba([220, 20, 20, 255]);
    }
    img.save(&path).expect("write test png");

    let mut part = Part::default();
    part.name = "Image".to_string();
    part.size = Vector3::new(20.0, 0.1, 20.0);
    part.color = [1.0, 1.0, 1.0];
    part.material = "SmoothPlastic".to_string();
    part.decal = Some(path.display().to_string());
    let mut scene = Scene::default();
    scene.parts = vec![part];
    renderer.upload_scene(&scene);

    let mut camera = Camera::default();
    camera.focus = glam::Vec3::new(0.0, 0.0, 0.0);
    camera.pitch = 1.5;
    camera.distance = 24.0;
    let lighting = LightingState::default();
    let rgba = renderer
        .render_to_rgba(&camera, &lighting)
        .expect("render");

    let px = centre_pixel(&rgba, 320, 240);
    assert!(
        px[0] > px[1] + 40 && px[0] > px[2] + 40,
        "expected a red decal at the centre, got {px:?}"
    );
    let _ = std::fs::remove_file(&path);
}
