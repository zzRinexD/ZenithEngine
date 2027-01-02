//! Interfaz de hardware de render sobre Vulkan.
//!
//! Todo el código `unsafe` del motor está confinado a este crate.

mod allocator;
mod background_pipeline;
mod composite_pipeline;
mod context;
mod depth;
mod error;
mod grid_pipeline;
mod ibl;
mod line_pipeline;
mod picking_pipeline;
mod renderer;
mod shadow;
mod texture;
mod tonemap_pipeline;
pub mod ui2d;
mod ui3d_pipeline;
mod ui_pipeline;
mod uniform;

pub mod pipeline;
pub mod shader_compile;

pub use allocator::{GpuAllocator, GpuBuffer};
pub use background_pipeline::BackgroundPipeline;
pub use composite_pipeline::CompositePipeline;
pub use context::{Context, GpuInfo, HeapInfo};
pub use depth::{
    DepthImage, choose_depth_format, create_depth, create_depth_with_usage, destroy_depth,
};
pub use error::RhiError;
pub use grid_pipeline::GridPipeline;
pub use line_pipeline::{
    LinePipeline, LineVertex, axis_endpoint, grid_and_gizmo_vertices, line_vertices_bytes,
};
pub use picking_pipeline::PickingPipeline;
pub use pipeline::{
    CubePipeline, PushConstants, Vertex, capsule_mesh, cube_indices, cube_vertices, plane_mesh,
    sphere_mesh,
};
pub use renderer::{
    AlphaMode, CapturedImage, DEFAULT_AMBIENT, DrawItem, FOV_Y, LightData, LightKind, Material,
    MaterialHandle, Mesh, OutlineSpec, PickItem, RenderOutput, Renderer, SubMesh,
};
pub use shadow::{
    Aabb, SHADOW_BIAS_BASE, SHADOW_BIAS_SLOPE, SHADOW_MAP_SIZE, SHADOW_PERSPECTIVE_NEAR,
    ShadowDump, ShadowPipeline, ShadowPush, clip_per_world, clip_per_world_depth,
    create_shadow_sampler, light_view_proj_area, light_view_proj_spot, perspective_clip_scale,
    texel_world_size,
};
pub use texture::{
    Texture, TextureWrapMode, create_cubemap, create_sampler, create_texture,
    create_texture_compressed, destroy_texture, mip_dimensions, mip_level_count, procedural_pixels,
    sampler_lod_range, supports_linear_blit,
};
pub use tonemap_pipeline::TonemapPipeline;
pub use ui_pipeline::UiPipeline;
pub use ui2d::{
    UI_ATLAS_SIZE, UI_VERTICES_PER_QUAD, UiAtlas, UiItem, UiTextAlignment, UiVertex, rotate_point,
    sorted_visible, text_start_x, to_ndc, ui_vertices_bytes,
};
pub use ui3d_pipeline::{Ui3dItem, Ui3dPipeline, Ui3dVertex, UiPlaneKind};
pub use uniform::{CameraUniform, GpuLight, MAX_LIGHTS, MAX_SHADOW_LIGHTS, MaterialUniform};

/// Resultado de las operaciones del RHI.
pub type Result<T> = std::result::Result<T, RhiError>;
