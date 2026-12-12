//! Adapts the editor scene snapshot to Rook's renderer types without
//! constructing a runtime DataModel or physics world.

use crate::{camera::Camera, lighting::LightingState, tools::ToolMode};
use rbx_core::{Part, PartShape, Scene};
use rook_content::decode::{image::Image, mesh::Mesh};
use rook_render::{
    DrawShape, ImageHash, ImagePlacement, Layer, Light, MaterialMaps, MeshHash, PartInstance,
    Scene as RookScene,
};
use rook_types::{Material, MaterialSet, NormalId, PartShape as RookPartShape};
use std::{fs, path::Path, sync::Arc};

pub(crate) fn camera(camera: &Camera) -> rook_render::Camera {
    let eye = camera.position();
    let eye = rook_glam::Vec3::new(eye.x, eye.y, eye.z);
    let focus = rook_glam::Vec3::new(camera.focus.x, camera.focus.y, camera.focus.z);
    let mut out = rook_render::Camera::look_at(eye, focus);
    out.fov_y = camera.fov_y_degrees;
    out.focus = Some(focus);
    out
}

pub(crate) fn lighting(state: &LightingState) -> rook_render::Lighting {
    let mut out = rook_render::Lighting::default();
    let sun = rook_glam::Vec3::new(
        state.sun_direction.x,
        state.sun_direction.y,
        state.sun_direction.z,
    )
    .normalize_or(rook_glam::Vec3::Y);
    // Rook's light units: the sun is 0.5 per unit of Brightness by day and
    // warms up near the horizon; the moon takes over below it
    // (`rook-scene` `lighting/sun.rs`).
    let (direction, color) = sun_and_moon(sun, state.brightness.max(0.0));
    out.sun_direction = direction;
    out.sun_color = color;
    out.ambient = state.ambient.to_array();
    out.outdoor_ambient = state.outdoor_ambient.to_array();
    out.fog_color = state.fog_color.to_array();
    out.fog_start = state.fog_start;
    out.fog_end = state.fog_end;
    out.global_shadows = state.global_shadows;
    out.prioritize_quality = matches!(
        state.technology,
        crate::lighting::LightingTechnology::ShadowMap
    );
    out.environment_specular = state.environment_specular_scale;
    out.environment_diffuse = state.environment_diffuse_scale;
    out.exposure = state.exposure_mul();
    // The time of day tints the sky, the sky lights surfaces and the sky's
    // reflections take it twice; Roblox's ColorShift_Top/Bottom warm the
    // sky's top and bottom on top of Rook's Studio default sky colors.
    out.sky_tint = sky_tint(state.clock_time);
    out.sky_top = add3(out.sky_top, state.color_shift_top.to_array());
    out.sky_bottom = add3(out.sky_bottom, state.color_shift_bottom.to_array());
    out
}

/// The sun's direction and its light in Rook's units: 0.5 per unit of
/// Brightness by day, yellowing and dimming towards the horizon; the moon
/// while the sun is down (`rook-scene` `lighting/sun.rs`, measured in Studio).
fn sun_and_moon(sun: rook_glam::Vec3, brightness: f32) -> (rook_glam::Vec3, [f32; 3]) {
    if sun.y > 0.0 {
        let warm = 1.0 - (-sun.y.max(0.0) / 0.04).exp();
        let t = ((sun.y - 0.045) / 0.105).clamp(0.0, 1.0);
        let blue = t * t * (3.0 - 2.0 * t);
        let color = [
            0.5 * warm * brightness,
            0.5 * warm * brightness,
            0.5 * blue * brightness,
        ];
        return (sun, color);
    }
    let moon = rook_glam::Vec3::new(-sun.x, -sun.y, sun.z);
    let fade = 1.0 - (-moon.y / 0.04).exp();
    const MOON_LIGHT: f32 = 0.031;
    (moon, [MOON_LIGHT * fade * brightness; 3])
}

/// The time of day's tint on the sky at `ClockTime` `hours`: 1 from 6:30 to
/// 17:30, rising at dawn through gray and falling at dusk through orange, 0
/// at night (`rook-scene` `lighting/sky.rs`, measured in Studio).
fn sky_tint(hours: f32) -> [f32; 3] {
    const TINTS: [(f32, [f32; 3]); 15] = [
        (6.0, [0.0, 0.0, 0.0]),
        (6.1, [0.14, 0.11, 0.09]),
        (6.2, [0.28, 0.24, 0.22]),
        (6.29, [0.45, 0.41, 0.39]),
        (6.38, [0.65, 0.63, 0.61]),
        (6.44, [0.82, 0.80, 0.78]),
        (6.5, [1.0, 1.0, 1.0]),
        (17.5, [1.0, 1.0, 1.0]),
        (17.62, [0.72, 0.66, 0.60]),
        (17.71, [0.55, 0.45, 0.37]),
        (17.8, [0.40, 0.29, 0.21]),
        (17.9, [0.25, 0.15, 0.08]),
        (18.0, [0.14, 0.06, 0.01]),
        (18.3, [0.0, 0.0, 0.0]),
        (24.0, [0.0, 0.0, 0.0]),
    ];
    let h = hours.rem_euclid(24.0);
    let Some(i) = TINTS.iter().position(|&(at, _)| at > h) else {
        return [0.0; 3];
    };
    if i == 0 {
        return [0.0; 3];
    }
    let ((h0, a), (h1, b)) = (TINTS[i - 1], TINTS[i]);
    let t = (h - h0) / (h1 - h0);
    [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t)
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Keeps each editor part at the same vector index in Rook's snapshot so
/// selection IDs and the existing Rustblox picking/gizmo code stay aligned.
pub(crate) fn scene(
    scene: &Scene,
    lighting: &LightingState,
    selected: Option<usize>,
    tool: ToolMode,
) -> (RookScene, Vec<(ImageHash, Arc<Image>)>) {
    let mut out = RookScene::default();
    out.lighting = self::lighting(lighting);
    let mut images = Vec::new();
    let mut decal_layers = Vec::new();

    for (index, part) in scene.parts.iter().enumerate() {
        let mut rendered = part_instance(part);
        if let Some(path) = part.mesh_file.as_deref().filter(|path| !path.is_empty()) {
            if let Ok(bytes) = fs::read(path) {
                let hash = MeshHash(*blake3::hash(&bytes).as_bytes());
                if let Ok(mut mesh) = Mesh::decode(&bytes) {
                    normalize_mesh(&mut mesh);
                    out.meshes.insert(hash, Arc::new(mesh));
                    rendered.shape = DrawShape::File(hash);
                    // Rook mesh files are unit-sized and are scaled by the
                    // part's Size, like the Rustblox mesh cache.
                    rendered.size = to_rook_vec(part.size);
                    rendered.material = Material::SmoothPlastic;
                    rendered.maps = MaterialMaps::NONE;
                }
            }
        }
        if let Some(path) = part.decal.as_deref().filter(|path| !path.is_empty()) {
            if let (Some(image), Ok(bytes)) = (read_image(path), fs::read(path)) {
                let hash = ImageHash(*blake3::hash(&bytes).as_bytes());
                images.push((hash, Arc::new(image)));
                let mut decal = rendered;
                decal.texture = None;
                decal.color = [1.0; 3];
                decal.layer = Layer::Image {
                    image: hash,
                    placement: ImagePlacement::Face(decal_face(part.decal_face.as_deref())),
                    z: 0,
                    on_transparent: part.transparency > 0.0,
                };
                decal.drawn_over = Some(index);
                decal.cast_shadow = false;
                decal_layers.push(decal);
            }
        }
        if Some(index) == selected {
            rendered.highlight = Some(1);
        }
        out.parts.push(rendered);
    }
    out.parts.extend(decal_layers);
    out.lighting.skybox = skybox(lighting, &mut images);

    if selected.is_some_and(|index| index < scene.parts.len()) {
        out.highlights.insert(
            1,
            rook_render::Highlight {
                fill: [0.2, 0.55, 1.0, 0.12],
                outline: [0.2, 0.6, 1.0, 1.0],
                on_top: true,
            },
        );
        append_gizmo(&mut out, scene, selected.unwrap(), tool);
    }

    (out, images)
}

/// The place's six skybox faces, in Rook's order (Up, Back, Front, Left,
/// Right, Down), once `insert` has resolved them to cached image files.
/// Rook draws the plain sky colors until all six are there.
fn skybox(
    state: &LightingState,
    images: &mut Vec<(ImageHash, Arc<Image>)>,
) -> Option<[ImageHash; 6]> {
    let sky = state.sky.as_ref()?;
    let faces = [
        sky.skybox_up_file.as_deref(),
        sky.skybox_bk_file.as_deref(),
        sky.skybox_ft_file.as_deref(),
        sky.skybox_lf_file.as_deref(),
        sky.skybox_rt_file.as_deref(),
        sky.skybox_dn_file.as_deref(),
    ];
    let mut hashes = [ImageHash([0; 32]); 6];
    for (hash, path) in hashes.iter_mut().zip(faces) {
        let path = path.filter(|path| !path.is_empty())?;
        let bytes = fs::read(Path::new(path)).ok()?;
        let image = Image::decode(&bytes).ok()?;
        *hash = ImageHash(*blake3::hash(&bytes).as_bytes());
        images.push((*hash, Arc::new(image)));
    }
    Some(hashes)
}

fn normalize_mesh(mesh: &mut Mesh) {
    if mesh.positions.is_empty() {
        return;
    }
    let mut min = rook_glam::Vec3::splat(f32::INFINITY);
    let mut max = rook_glam::Vec3::splat(f32::NEG_INFINITY);
    for position in &mesh.positions {
        let point = rook_glam::Vec3::from_array(*position);
        min = min.min(point);
        max = max.max(point);
    }
    let center = (min + max) * 0.5;
    let size = (max - min).max(rook_glam::Vec3::splat(0.0001));
    for position in &mut mesh.positions {
        *position = ((rook_glam::Vec3::from_array(*position) - center) / size).to_array();
    }
    // Positions were scaled by 1/size, so normals use the inverse-transpose: scale by size.
    for normal in &mut mesh.normals {
        let scaled = rook_glam::Vec3::from_array(*normal) * size;
        *normal = scaled.normalize_or_zero().to_array();
    }
}

fn read_image(path: &str) -> Option<Image> {
    let bytes = fs::read(Path::new(path)).ok()?;
    Image::decode(&bytes).ok()
}

/// The face a `Decal`/`Texture` covers, from the place's `Face` enum name
/// (`Top` when absent or unrecognised).
fn decal_face(name: Option<&str>) -> NormalId {
    match name.map(str::trim) {
        Some("Right") => NormalId::Right,
        Some("Back") => NormalId::Back,
        Some("Left") => NormalId::Left,
        Some("Bottom") => NormalId::Bottom,
        Some("Front") => NormalId::Front,
        _ => NormalId::Top,
    }
}

fn part_instance(part: &Part) -> PartInstance {
    let shape = match part.shape {
        PartShape::Block => RookPartShape::Block,
        PartShape::Ball => RookPartShape::Ball,
        PartShape::Cylinder => RookPartShape::Cylinder,
        PartShape::Wedge => RookPartShape::Wedge,
        PartShape::CornerWedge => RookPartShape::CornerWedge,
    };
    let r = part.cframe.rotation;
    let rotation = rook_glam::Mat3::from_cols(
        rook_glam::Vec3::new(r[0][0], r[1][0], r[2][0]),
        rook_glam::Vec3::new(r[0][1], r[1][1], r[2][1]),
        rook_glam::Vec3::new(r[0][2], r[1][2], r[2][2]),
    );
    let position = rook_glam::Vec3::new(
        part.cframe.position.x,
        part.cframe.position.y,
        part.cframe.position.z,
    );
    let size = to_rook_vec(part.size);
    let mut out = PartInstance::plain(DrawShape::Part(shape), position, rotation, size);
    out.color = part.color;
    out.transparency = part.transparency.clamp(0.0, 1.0);
    out.reflectance = part.reflectance.clamp(0.0, 1.0);
    out.cast_shadow = part.cast_shadow;
    out.material = Material::from_name(&part.material).unwrap_or(Material::Plastic);
    out.material_set = MaterialSet::Legacy;
    out
}

fn append_gizmo(out: &mut RookScene, scene: &Scene, selected: usize, tool: ToolMode) {
    if tool == ToolMode::Select {
        return;
    }
    let Some(part) = scene.parts.get(selected) else {
        return;
    };
    let center = rook_glam::Vec3::new(part.position.x, part.position.y, part.position.z);
    let len = (part.size.x.max(part.size.y).max(part.size.z) * 1.5).clamp(1.5, 12.0);
    let thick = (len * 0.03).max(0.06);
    let axes = [
        (rook_glam::Vec3::X, [0.95, 0.2, 0.2]),
        (rook_glam::Vec3::Y, [0.2, 0.9, 0.2]),
        (rook_glam::Vec3::Z, [0.25, 0.45, 1.0]),
    ];
    for (axis, color) in axes {
        match tool {
            ToolMode::Move | ToolMode::Transform | ToolMode::Scale => {
                let size = axis * len + (rook_glam::Vec3::ONE - axis.abs()) * thick;
                push_gizmo_part(out, center + axis * (len * 0.5), size, color);
                if tool == ToolMode::Scale {
                    push_gizmo_part(
                        out,
                        center + axis * len,
                        rook_glam::Vec3::splat(thick * 4.0),
                        color,
                    );
                }
            }
            ToolMode::Rotate => {
                let u = if axis.y.abs() > 0.5 {
                    rook_glam::Vec3::X
                } else {
                    axis.cross(rook_glam::Vec3::Y).normalize_or_zero()
                };
                let v = axis.cross(u).normalize_or_zero();
                let radius = len * 0.8;
                let segments = 32;
                for i in 0..segments {
                    let a0 = i as f32 / segments as f32 * std::f32::consts::TAU;
                    let a1 = (i + 1) as f32 / segments as f32 * std::f32::consts::TAU;
                    let p0 = center + (u * a0.cos() + v * a0.sin()) * radius;
                    let p1 = center + (u * a1.cos() + v * a1.sin()) * radius;
                    let direction = (p1 - p0).normalize_or_zero();
                    let rotation =
                        rook_glam::Quat::from_rotation_arc(rook_glam::Vec3::X, direction);
                    let mut segment = PartInstance::plain(
                        DrawShape::Part(RookPartShape::Block),
                        (p0 + p1) * 0.5,
                        rook_glam::Mat3::from_quat(rotation),
                        rook_glam::Vec3::new((p1 - p0).length() * 1.2, thick * 1.5, thick * 1.5),
                    );
                    segment.color = color;
                    segment.light = Light::Unlit;
                    segment.on_top = true;
                    out.parts.push(segment);
                }
            }
            ToolMode::Select => {}
        }
    }
}

fn push_gizmo_part(
    out: &mut RookScene,
    position: rook_glam::Vec3,
    size: rook_glam::Vec3,
    color: [f32; 3],
) {
    let mut gizmo = PartInstance::plain(
        DrawShape::Part(RookPartShape::Block),
        position,
        rook_glam::Mat3::IDENTITY,
        size,
    );
    gizmo.color = color;
    gizmo.light = Light::Unlit;
    gizmo.on_top = true;
    out.parts.push(gizmo);
}

fn to_rook_vec(v: rbx_core::Vector3) -> rook_glam::Vec3 {
    rook_glam::Vec3::new(v.x, v.y, v.z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    /// Renders the editor scene through Rook's pipeline offscreen and checks
    /// that a red baseplate fills the frame, so the bridge, camera and
    /// renderer stay wired together.
    #[test]
    fn a_red_baseplate_renders_through_rook() {
        let _ = rook_platform::install(rook_platform::Platform::native());
        let instance = wgpu::Instance::new(crate::instance_descriptor());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }));
        let Ok(adapter) = adapter else {
            eprintln!("no GPU adapter; skipping the Rook render check");
            return;
        };
        let (device, queue) = pollster::block_on(
            adapter.request_device(&rook_render::Renderer::device_descriptor(&adapter)),
        )
        .expect("request device");

        const SIZE: u32 = 128;
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer =
            rook_render::Renderer::new(&adapter, device.clone(), queue.clone(), FORMAT);
        renderer.size_targets(SIZE, SIZE);

        let mut scene = Scene::default();
        let plate = &mut scene.parts[0];
        plate.color = [1.0, 0.0, 0.0];
        plate.material = "Plastic".to_string();
        let lighting = LightingState::default();
        let (rook_scene, images) = self::scene(&scene, &lighting, None, ToolMode::Select);
        renderer.take_images(images);
        renderer.set_scene(&rook_scene);

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rook-bridge-test"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let camera = self::camera(&Camera::default());
        // A few frames so deferred lighting/shadows settle before the readback.
        for _ in 0..3 {
            renderer.render(&view, SIZE, SIZE, &camera);
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rook-bridge-test-readback"),
            size: (SIZE * SIZE * 4) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rook-bridge-test-copy"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE * 4),
                    rows_per_image: Some(SIZE),
                },
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll GPU");
        let [r, g, b] = {
            let data = slice.get_mapped_range().expect("mapped readback");
            let center = ((SIZE / 2) * SIZE + SIZE / 2) as usize * 4;
            [data[center], data[center + 1], data[center + 2]]
        };
        readback.unmap();
        assert!(
            r > 80 && r > g * 2 && r > b * 2,
            "expected a red frame, got ({r}, {g}, {b})"
        );
    }
}
