pub mod camera;
pub mod culling;
pub mod embedded;
pub mod lighting;
pub mod materials;
pub mod mesh;
pub mod native_viewport;
pub mod renderer;
mod rook_bridge;
pub mod scene_pass;
pub mod textures;
pub mod tools;

pub use camera::Camera;
pub use embedded::EmbeddedViewport;
pub use lighting::{sun_direction_from_clock, LightingState, LightingTechnology};
pub use native_viewport::{spawn_native_viewport, NativeViewportHandle, ViewportSharedState};
pub use renderer::{AaMode, ViewportRenderer};

/// Build a wgpu instance descriptor that prefers DXC on Windows. FXC does not
/// accept the shader model target emitted by wgpu for this renderer; DXC is
/// bundled alongside the Qt runtime in packaged builds.
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    #[cfg(windows)]
    {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // Rook's light-volume compute pipeline fails to build on DX12 here (E_INVALIDARG),
        // so Windows defaults to Vulkan. `WGPU_BACKEND` still overrides this.
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::VULKAN);
        if let Some(dir) = dxc_directory() {
            descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
                dxc_path: dir.join("dxcompiler.dll").to_string_lossy().into_owned(),
            };
        }
        return descriptor;
    }

    #[cfg(not(windows))]
    {
        wgpu::InstanceDescriptor::new_without_display_handle()
    }
}

#[cfg(windows)]
fn dxc_directory() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
        }
    }
    for variable in ["QTDIR", "QT_DIR"] {
        if let Some(qt_dir) = std::env::var_os(variable) {
            candidates.push(std::path::PathBuf::from(qt_dir).join("bin"));
        }
    }
    if let Some(sdk_dir) = std::env::var_os("WindowsSdkDir") {
        let sdk_dir = std::path::PathBuf::from(sdk_dir);
        candidates.push(sdk_dir.join("Redist/D3D/x64"));
        if let Some(version) = std::env::var_os("WindowsSDKVersion") {
            candidates.push(
                sdk_dir
                    .join("bin")
                    .join(version.to_string_lossy().trim_end_matches('\\'))
                    .join("x64"),
            );
        }
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles(x86)") {
        candidates.push(
            std::path::PathBuf::from(program_files)
                .join("Windows Kits/10/Redist/D3D/x64"),
        );
    }
    candidates.push(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join(".tools/Qt/6.8.3/msvc2022_64/bin"),
    );

    candidates.into_iter().find(|dir| {
        dir.join("dxcompiler.dll").is_file() && dir.join("dxil.dll").is_file()
    })
}
