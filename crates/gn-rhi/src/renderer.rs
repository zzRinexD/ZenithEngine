//! Swapchain, frame loop, depth, geometría del cubo y captura PNG.

use std::{collections::HashSet, slice, sync::Arc};

use ash::{khr::swapchain, vk};
use gn_core::{
    Camera,
    compressed_texture::CompressedTextureData,
    store::{Cache, Handle, MaterialTag, MeshTag, content_hash},
};
use gn_log::{error, info, warn};
use gn_math::{Mat4, Vec3};
use gpu_allocator::{MemoryLocation, vulkan::Allocation};

use crate::{
    Aabb, BackgroundPipeline, CameraUniform, CompositePipeline, Context, CubePipeline, DepthImage,
    GpuAllocator, GpuBuffer, GridPipeline, LinePipeline, LineVertex, MAX_LIGHTS, MAX_SHADOW_LIGHTS,
    MaterialUniform, PickingPipeline, PushConstants, Result, RhiError, SHADOW_BIAS_BASE,
    SHADOW_BIAS_SLOPE, SHADOW_MAP_SIZE, ShadowDump, ShadowPipeline, ShadowPush, Texture,
    TonemapPipeline, Ui3dItem, Ui3dPipeline, Ui3dVertex, UiAtlas, UiItem, UiPipeline, Vertex,
    choose_depth_format, clip_per_world, clip_per_world_depth, composite_pipeline::CompositePush,
    create_cubemap, create_depth, create_depth_with_usage, create_sampler, create_shadow_sampler,
    create_texture, create_texture_compressed, cube_indices, cube_vertices, destroy_depth,
    destroy_texture, grid_and_gizmo_vertices, light_view_proj_area, light_view_proj_spot,
    line_vertices_bytes, mip_level_count, perspective_clip_scale, procedural_pixels,
    texel_world_size, ui_vertices_bytes,
};

const FRAMES_IN_FLIGHT: usize = 2;
/// Campo de visión vertical del renderer (radianes, ~69°). Público para que
/// el editor proyecte el gizmo del Viewport con la misma cámara (5c, D97).
pub const FOV_Y: f32 = 1.2;
const NEAR: f32 = 0.1;

/// ¿Hay que recrear la swapchain? No si el extent pedido es igual al actual y
/// no hay OUT_OF_DATE/SUBOPTIMAL; 0x0 nunca recrea (ventana minimizada).
pub fn should_recreate_swapchain(current: (u32, u32), requested: (u32, u32), force: bool) -> bool {
    if requested.0 == 0 || requested.1 == 0 {
        return false;
    }
    force || requested != current
}
/// Redondea al alineamiento pedido (row pitch del readback).
fn align_up(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
}

/// Proyección de la cámara con la convención única del motor (D47):
/// reverse-Z infinita Y-up RH.
fn camera_proj(aspect: f32, near: f32) -> Mat4 {
    gn_core::reverse_z_perspective(FOV_Y, aspect, near)
}

/// Deja un mapa de sombras en `SHADER_READ_ONLY_OPTIMAL` y con el fondo (1.0)
/// escrito, para que el descriptor sea válido ya en el primer frame, también
/// con `--no-light`/`--no-shadows`, donde no se graba el pase (D75).
fn init_shadow_layout(
    ctx: &Context,
    command_pool: vk::CommandPool,
    image: &DepthImage,
) -> Result<()> {
    let device = &ctx.device;
    let allocate = vk::CommandBufferAllocateInfo::default()
        .command_pool(command_pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    // SAFETY: pool vivo; el command buffer se libera al final.
    unsafe {
        let cb = device.allocate_command_buffers(&allocate)?[0];
        device.begin_command_buffer(
            cb,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::DEPTH)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);
        let to_attachment = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS)
            .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image.image)
            .subresource_range(range);
        device.cmd_pipeline_barrier2(
            cb,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_attachment)),
        );
        let clear = vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 1.0,
                stencil: 0,
            },
        };
        let attachment = vk::RenderingAttachmentInfo::default()
            .image_view(image.view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(clear);
        let extent = vk::Extent2D {
            width: SHADOW_MAP_SIZE,
            height: SHADOW_MAP_SIZE,
        };
        let rendering = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            })
            .layer_count(1)
            .depth_attachment(&attachment);
        device.cmd_begin_rendering(cb, &rendering);
        device.cmd_end_rendering(cb);
        let to_read = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
            .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
            .old_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image.image)
            .subresource_range(range);
        device.cmd_pipeline_barrier2(
            cb,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
        );
        device.end_command_buffer(cb)?;
        let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
        let submit = vk::SubmitInfo::default().command_buffers(slice::from_ref(&cb));
        device.queue_submit(ctx.queue, slice::from_ref(&submit), fence)?;
        device.wait_for_fences(slice::from_ref(&fence), true, u64::MAX)?;
        device.destroy_fence(fence, None);
        device.free_command_buffers(command_pool, slice::from_ref(&cb));
    }
    Ok(())
}

/// Destino offscreen del viewport del editor (D80): imagen de color del
/// tamaño del panel, recreada al cambiar de tamaño. Se renderiza y se lee
/// de vuelta a CPU en cada frame pedido; nunca se presenta.
struct OffscreenTarget {
    image: vk::Image,
    view: vk::ImageView,
    allocation: Allocation,
    extent: vk::Extent2D,
    format: vk::Format,
}

/// Recursos que se recrean al cambiar el tamaño o invalidarse el swapchain.
struct Bundle {
    handle: vk::SwapchainKHR,
    format: vk::Format,
    extent: vk::Extent2D,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    /// Un semáforo POR IMAGEN del swapchain.
    render_finished: Vec<vk::Semaphore>,
}

/// Imagen capturada del frame, ya en RGBA8.
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub center: [u8; 4],
}

/// Resultado de un frame: captura de color y/o volcado del mapa de sombras.
#[derive(Default)]
pub struct RenderOutput {
    pub captured: Option<CapturedImage>,
    pub shadow_dump: Option<ShadowDump>,
}

/// Claves de cachÃ© por contenido (D56). El hash es FNV-1a de 64 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextureKey {
    hash: u64,
    srgb: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MeshKey {
    hash: u64,
}

use crate::TextureWrapMode;

/// Modo de alfa de un material en GPU. Coincide en valor con el `alpha_mode`
/// que recibe el shader por push constants (0 opaco, 1 máscara, 2 mezcla).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlphaMode {
    #[default]
    Opaque = 0,
    Mask = 1,
    Blend = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    texture: TextureKey,
    color: [u32; 4],
    wrap_mode: TextureWrapMode,
    alpha_mode: AlphaMode,
    alpha_cutoff_bits: u32,
    metallic_factor_bits: u32,
    roughness_factor_bits: u32,
    normal_scale_bits: u32,
    double_sided: bool,
    /// Textura emissiva (lineal): separa materiales con la misma albedo y
    /// emisión distinta en la caché (D155).
    emissive_texture: TextureKey,
    /// Bits del factor de emisión glTF (base, sin aplicar strength).
    emissive_factor_bits: [u32; 3],
    /// Bits de la intensidad de emisión glTF (KHR_materials_emissive_strength).
    emissive_strength_bits: u32,
    /// Modo spec/gloss (KHR_materials_pbrSpecularGlossiness) y sus factores.
    spec_gloss: bool,
    specular_factor_bits: [u32; 3],
    glossiness_factor_bits: u32,
    /// Textura specularGlossiness (sRGB: RGB especular, A glossiness).
    specular_glossiness_texture: TextureKey,
}

fn cube_mesh_key() -> MeshKey {
    let mut bytes = Vec::new();
    for vertex in cube_vertices() {
        for value in [
            vertex.position[0],
            vertex.position[1],
            vertex.position[2],
            vertex.normal[0],
            vertex.normal[1],
            vertex.normal[2],
            vertex.uv[0],
            vertex.uv[1],
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    MeshKey {
        hash: content_hash(&bytes),
    }
}
/// Píxel del fallback metallic/roughness: dieléctrico (B=metallic 0) y
/// rugoso (G=roughness 0.8). Va en UNORM porque son datos, no color.
const DEFAULT_MR_PIXEL: [u8; 4] = [0, 204, 0, 255];

fn texture_key(rgba: &[u8]) -> TextureKey {
    TextureKey {
        hash: content_hash(rgba),
        srgb: true,
    }
}

/// Clave para texturas de datos (normal, MR, AO, emisiva): mismos bytes que
/// `texture_key` pero en espacio lineal (`srgb: false`) para no chocar en caché.
fn linear_texture_key(rgba: &[u8]) -> TextureKey {
    TextureKey {
        hash: content_hash(rgba),
        srgb: false,
    }
}
/// Tipos de marcador expuestos a `gn-scene` (D55): los handles son fuerte y
/// generation-safe sin que la escena dependa de Vulkan.
pub type Mesh = MeshTag;
pub type Material = MaterialTag;
/// Compatibilidad con el nombre usado antes de 3c.5.
pub type MaterialHandle = Handle<Material>;

/// Ítem de dibujo: malla + material + matriz de modelo. Ambos handles son
/// fuertes y genéricos (`Store<GpuMesh>` / `Store<GpuMaterial>`).
#[derive(Debug, Clone)]
pub struct DrawItem {
    pub mesh: Handle<Mesh>,
    pub material: Handle<Material>,
    pub model: Mat4,
}

/// Ítem del pass de picking del editor (D84): el ítem a dibujar y el color
/// plano que lo identifica (`[0,0,0]` está reservado para el fondo).
#[derive(Debug, Clone)]
pub struct PickItem {
    pub item: DrawItem,
    pub id: [u8; 3],
}

/// Formato del destino de picking: UNORM, para leer el código exacto sin
/// la conversión sRGB del framebuffer principal.
const PICKING_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

/// Intensidad ambiental por defecto (común a editor, runtime y gn-app).
pub const DEFAULT_AMBIENT: f32 = 0.70;

/// Contorno de selección para `render_offscreen_with_outline` (D87): los
/// ítems de picking, el color que identifica a la entidad seleccionada y
/// el grosor del anillo en píxeles del render.
#[derive(Debug, Clone, Copy)]
pub struct OutlineSpec<'a> {
    pub items: &'a [PickItem],
    pub selected_id: [u8; 3],
    pub thickness_px: u32,
}

/// Sección de índices de una sub-malla agrupada por material (D155).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubMesh {
    pub index_offset: u32,
    pub index_count: u32,
    pub material_index: usize,
}

/// Malla en GPU: valor del `Store<GpuMesh>`.
pub struct GpuMesh {
    vertex: GpuBuffer,
    index: GpuBuffer,
    index_count: u32,
    /// Caja local de los vértices (para ajustar el mapa de sombras).
    bounds: Aabb,
    /// Sub-mallas agrupadas por material (D155). Vacío = malla de un solo bloque.
    pub sub_meshes: Vec<SubMesh>,
    /// Materiales asociados al modelo (uno por material_index). Vacío = usar el
    /// material del DrawItem (compatibilidad).
    pub materials: Vec<MaterialHandle>,
}

/// Material en GPU: set de descriptor + color + textura (handle fuerte que
/// mantiene viva la imagen/vista mientras el material exista).
pub struct GpuMaterial {
    set: vk::DescriptorSet,
    /// UBO propio del material. Se conserva vivo para que el descriptor set no
    /// referencie memoria liberada; el binding ya apunta al buffer.
    #[allow(dead_code)]
    material_ubo: Option<GpuBuffer>,
    color: [f32; 4],
    wrap_mode: TextureWrapMode,
    uv_tiling: [f32; 2],
    uv_offset: [f32; 2],
    uv_rotation: f32,
    /// Modo de alfa (opaco, máscara con corte o mezcla transparente).
    alpha_mode: AlphaMode,
    /// Umbral de `discard` para `AlphaMode::Mask`.
    alpha_cutoff: f32,
    /// Handle fuerte: mantiene viva la textura mientras el material exista.
    #[allow(dead_code)]
    texture: Handle<Texture>,
    /// Textura normal (handle fuerte).
    #[allow(dead_code)]
    normal_texture: Handle<Texture>,
    /// Textura metallic/roughness (handle fuerte).
    #[allow(dead_code)]
    mr_texture: Handle<Texture>,
    /// Textura emissive (handle fuerte).
    #[allow(dead_code)]
    emissive_texture: Handle<Texture>,
    /// Fuerza de oclusión ambiente.
    #[allow(dead_code)]
    occlusion_strength: f32,
    /// Escala del mapa de normales (glTF normalTexture.scale).
    normal_scale: f32,
    /// glTF doubleSided: usa la variante de pipeline sin culling.
    double_sided: bool,
    /// Factor metálico glTF aplicado al canal B de MR.
    #[allow(dead_code)]
    metallic_factor: f32,
    /// Factor de rugosidad glTF aplicado al canal G de MR.
    #[allow(dead_code)]
    roughness_factor: f32,
    /// Textura de oclusión ambiente (handle fuerte).
    #[allow(dead_code)]
    ao_texture: Handle<Texture>,
}

/// Renderer del cubo con depth reverse-Z.
pub struct Renderer {
    ctx: Arc<Context>,
    swapchain_loader: swapchain::Device,
    /// `None` en el renderer sin superficie del editor (D80): manda el
    /// destino offscreen y `render` (swapchain) es un error claro.
    bundle: Option<Bundle>,
    /// Destino offscreen (solo renderer sin swapchain) y su depth por frame.
    offscreen: Option<OffscreenTarget>,
    offscreen_depths: Vec<DepthImage>,
    /// Pass de picking del editor (D84) y su destino UNORM + depths.
    picking_pipeline: PickingPipeline,
    /// Variante sin depth para la silueta perpetua (D94).
    picking_pipeline_flat: PickingPipeline,
    picking_target: Option<OffscreenTarget>,
    picking_depths: Vec<DepthImage>,
    /// Composición del contorno en GPU (D87): pipeline, destino de salida
    /// (mismo formato que la escena) y su descriptor set (escena + máscara).
    composite_pipeline: CompositePipeline,
    composite_set: vk::DescriptorSet,
    /// Pool propio del set de composición (D92): sin comer capacidad al
    /// pool de materiales de la escena.
    composite_pool: vk::DescriptorPool,
    composite_target: Option<OffscreenTarget>,
    /// Destinos HDR por frame en vuelo (RGBA16F) para la escena lineal.
    scene_hdr_targets: Vec<Option<OffscreenTarget>>,
    /// Pipeline de tonemap (Khronos PBR Neutral) fullscreen.
    tonemap_pipeline: TonemapPipeline,
    tonemap_pool: vk::DescriptorPool,
    tonemap_sets: Vec<vk::DescriptorSet>,
    tonemap_sampler: vk::Sampler,
    /// Exposición de la cámara (multiplicador lineal antes del tonemap).
    exposure: f32,
    format: vk::Format,
    depth_format: vk::Format,
    extent: vk::Extent2D,
    command_pool: vk::CommandPool,
    command_buffers: Vec<vk::CommandBuffer>,
    pipeline: CubePipeline,
    grid_pipeline: GridPipeline,
    background_pipeline: BackgroundPipeline,
    line_pipeline: LinePipeline,
    descriptor_pool: vk::DescriptorPool,
    descriptor_sets: Vec<vk::DescriptorSet>,
    uniform_buffers: Vec<GpuBuffer>,
    /// Almacenes de recursos GPU (D54/D55). Generation y refcount viven aquí.
    meshes: Cache<MeshKey, GpuMesh>,
    materials: Cache<MaterialKey, GpuMaterial>,
    textures: Cache<TextureKey, Texture>,
    /// Cubo, material y textura procedural de la demo (siempre vivos).
    cube_mesh: Handle<Mesh>,
    default_material: Handle<Material>,
    /// Handle fuerte de la textura procedural (sostiene el slot).
    #[allow(dead_code)]
    default_texture: Handle<Texture>,
    white_texture: Handle<Texture>,
    /// Blanco lineal 1x1 (UNORM) para AO por defecto: dato, no color.
    white_linear_texture: Handle<Texture>,
    normal_texture: Handle<Texture>,
    black_texture: Handle<Texture>,
    /// MR por defecto dieléctrico (UNORM): G=0.8 rugosidad, B=0 metallic.
    default_mr_texture: Handle<Texture>,
    /// UBO por defecto para materiales sin parámetros propios (binding 6).
    default_material_ubo: Option<GpuBuffer>,
    /// Infraestructura IBL (B.1).
    ibl_layout: vk::DescriptorSetLayout,
    ibl_set: vk::DescriptorSet,
    ibl_sampler: vk::Sampler,
    brdf_lut: Handle<Texture>,
    fallback_cubemap: Handle<Texture>,
    irradiance_texture: Handle<Texture>,
    /// Claves ya avisadas: un aviso por handle inválido y tipo.
    warned_invalid: HashSet<(&'static str, u32, u32)>,
    /// Frame lógico monotóno para la destrucción diferida (nunca `frame_index`).
    frame_counter: u64,
    sampler: vk::Sampler,
    sampler_clamp: vk::Sampler,
    line_vertex_buffer: Option<GpuBuffer>,
    line_vertex_count: usize,
    /// Pipeline 2D de UI (encima del 3D, sin profundidad) y su atlas.
    ui_pipeline: UiPipeline,
    /// Pipeline de UI diegética 3D (D134), con test de profundidad.
    ui3d_pipeline: Ui3dPipeline,
    /// Pool compartido por los sets de UI 2D y 3D.
    ui_pool: vk::DescriptorPool,
    ui_set: vk::DescriptorSet,
    /// Set del pase 3D: atlas (0/1) + UBO `view_proj` (2).
    ui3d_set: vk::DescriptorSet,
    /// UBO de 64 B (Mat4 `view_proj`) para la UI diegética 3D.
    ui3d_ubo: Option<GpuBuffer>,
    ui_sampler: vk::Sampler,
    ui_atlas: UiAtlas,
    /// Atlas en VRAM (se recrea cuando entran glifos o imágenes nuevas).
    ui_texture: Option<Texture>,
    /// Elementos pendientes de dibujar (los fija el anfitrión antes del render).
    ui_items: Vec<UiItem>,
    /// Vértices de UI por frame en vuelo (se reescriben cada frame).
    ui_vertex_buffers: Vec<Option<GpuBuffer>>,
    /// Nº de vértices de UI del frame que se está grabando.
    ui_vertex_count: u32,
    /// Vértices de UI diegética 3D pendientes del siguiente render (D134).
    ui3d_vertices: Vec<Ui3dVertex>,
    /// Vértices de UI diegética 3D por frame en vuelo.
    ui3d_vertex_buffers: Vec<Option<GpuBuffer>>,
    /// Nº de vértices de UI diegética 3D del frame que se está grabando.
    ui3d_vertex_count: u32,
    depths: Vec<DepthImage>,
    /// Mapas de sombras por slot y frame en vuelo (D75, 4e revisión):
    /// índice `[slot][frame]`, con un mapa de 4096² por luz que
    /// proyecta (máximo `MAX_SHADOW_LIGHTS`). El frame N+1 no puede
    /// reescribir el que la GPU aún lee para el frame N. `Option`
    /// solo para poder liberarlos en `Drop`.
    shadow_images: [Vec<Option<DepthImage>>; MAX_SHADOW_LIGHTS],
    shadow_pipeline: ShadowPipeline,
    shadow_sampler: vk::Sampler,
    /// `--no-shadows`: sin pase y el shader devuelve shadow = 1.
    shadows_enabled: bool,
    /// Radio del kernel PCF (0..3), de `--shadow-pcf` (D76).
    shadow_pcf_radius: u32,
    /// Separación entre taps del PCF (1..=8), de `--shadow-spread` (D77).
    shadow_spread: f32,
    fences: Vec<vk::Fence>,
    acquire_semaphores: Vec<vk::Semaphore>,
    allocator: GpuAllocator,
    frame_index: usize,
    needs_recreate: bool,
    old_retired: bool,
    no_helpers: bool,
    /// Interruptor PBR en vivo (D155).
    pbr_enabled: bool,
    no_grid: bool,
    no_vsync: bool,
    near: f32,
    last_acquire_ms: f32,
    /// Luces direccionales en uso (4e, D105): como máximo
    /// `MAX_LIGHTS`, en el orden recibido. Vacío =
    /// sin luz (el shader devuelve el albedo tal cual: `--no-light`).
    lights: Vec<LightData>,
    /// Ambiente escalar, sumado una sola vez (no por luz).
    ambient: f32,
    /// Aviso de exceso de luces ya emitido para esta racha (el
    /// llamante renueva la lista cada frame: sin esta guarda el log
    /// se llenaría de avisos repetidos).
    lights_overflow_warned: bool,
    /// Igual para el exceso de luces con sombra sobre el tope de 4.
    shadow_overflow_warned: bool,
    /// Pases de sombras grabados en total (4e revisión): el contador
    /// que permite probar que la caché no repite pases sin cambios.
    /// `Cell` porque `record` graba con `&self` (presta el device).
    shadow_passes: std::cell::Cell<u64>,
    /// Huella de la escena/luz con la que se grabó cada mapa
    /// `[slot][frame]` (caché 4c.6 parcial, D105): si la huella actual
    /// coincide, el mapa se reutiliza sin regrabar el pase. Por frame
    /// en vuelo porque cada uno tiene su propia imagen.
    shadow_cache: [[Option<u64>; FRAMES_IN_FLIGHT]; MAX_SHADOW_LIGHTS],
}

/// Tipo de luz para el renderer (espejo de `gn_scene::LightKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightKind {
    /// Luz infinita: sin atenuación, dirección = -Z de la entidad.
    #[default]
    Directional,
    /// Luz de punto: atenúa con la distancia y el rango.
    Point,
    /// Luz focal: punto + cono alrededor de la dirección.
    Spot,
    /// Luz de cuadrado (área): punto representativo sobre un cuadrado.
    Area,
}

impl LightKind {
    /// Tipo por el nombre corto compartido con `gn_scene` (`"point"`...).
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "directional" => Some(LightKind::Directional),
            "point" => Some(LightKind::Point),
            "spot" => Some(LightKind::Spot),
            "area" => Some(LightKind::Area),
            _ => None,
        }
    }

    /// Valor que viaja en el UBO (`lights_pos.w`).
    fn shader_code(self) -> f32 {
        match self {
            LightKind::Directional => 0.0,
            LightKind::Point => 1.0,
            LightKind::Spot => 2.0,
            LightKind::Area => 3.0,
        }
    }
}

/// Una luz para el renderer (4e, D105): tipo, geometría en mundo, color
/// lineal, intensidad y parámetros. Es el espejo renderizable de
/// `gn_scene::LightData` (`gn-rhi` no depende de `gn-scene`); quien llama
/// convierte campo a campo.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LightData {
    pub kind: LightKind,
    /// Dirección de propagación en mundo (direccional y foco).
    pub direction: [f32; 3],
    /// Posición en mundo (punto, foco y área).
    pub position: [f32; 3],
    /// Color lineal de la luz.
    pub color: [f32; 3],
    /// Intensidad que multiplica a color y al término N·L.
    pub intensity: f32,
    /// Alcance en unidades del mundo (punto, foco y área).
    pub range: f32,
    /// Cono del foco en grados (interior pleno, exterior apagado).
    pub inner_angle: f32,
    pub outer_angle: f32,
    /// Lado del cuadrado de la luz de área.
    pub size: f32,
    /// Candidata a proyectar su propia sombra: direccionales, puntos,
    /// focos (spot) y áreas reciben slot (máximo `MAX_SHADOW_LIGHTS`);
    /// las demás iluminan sin sombra.
    pub casts_shadow: bool,
}

/// Prepara la lista de luces para el UBO (4e, D105): se quedan las
/// primeras `MAX_LIGHTS`; el segundo valor dice si hubo
/// exceso que recortar. Función pura para poder fijar la regla con
/// tests sin GPU.
fn prepare_lights(lights: &[LightData]) -> (Vec<LightData>, bool) {
    let overflow = lights.len() > MAX_LIGHTS;
    (lights.iter().take(MAX_LIGHTS).copied().collect(), overflow)
}

/// Regla de los slots de sombra (4e revisión, D105, determinista):
/// cada luz DIRECCIONAL, FOCAL (spot), PUNTO o ÁREA marcada recibe el
/// siguiente slot libre (0..4) en el orden de la lista ya recortada
/// a 8; las no marcadas y las que exceden el tope de 4 reciben -1
/// (iluminan sin sombra). El segundo valor dice si hubo exceso sobre
/// el tope. Función pura para fijar la regla con tests sin GPU.
fn shadow_slots(lights: &[LightData]) -> (Vec<i32>, bool) {
    let mut slots = Vec::with_capacity(lights.len());
    let mut next_slot = 0i32;
    let mut overflow = false;
    for light in lights {
        let shadow_slot_kind = matches!(
            light.kind,
            LightKind::Directional | LightKind::Spot | LightKind::Point | LightKind::Area
        );
        if light.casts_shadow && shadow_slot_kind {
            if (next_slot as usize) < MAX_SHADOW_LIGHTS {
                slots.push(next_slot);
                next_slot += 1;
            } else {
                slots.push(-1);
                overflow = true;
            }
        } else {
            slots.push(-1);
        }
    }
    (slots, overflow)
}

/// Huella de todo lo que cambia el CONTENIDO de un mapa de sombras
/// (4e revisión, caché 4c.6): la matriz de la luz de ese slot
/// (captura la dirección de las direccionales o la posición de
/// puntos/focos), caja envolvente de la escena e ítems que
/// proyectan (malla, validez y matriz de modelo). No incluye cámara
/// (el mapa no depende de ella: mover solo la cámara reutiliza),
/// ni color, intensidad o ambiente (no afectan a la profundidad
/// grabada), ni radio/spread del PCF (solo afectan al muestreo
/// posterior).
fn shadow_fingerprint(
    draw_items: &[DrawItem],
    valid_items: &[(bool, bool)],
    bounds: Option<&Aabb>,
    light_matrix: Mat4,
    shadow_flags: &[u8],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for value in light_matrix.to_cols_array() {
        value.to_bits().hash(&mut hasher);
    }
    match bounds {
        Some(bounds) => {
            true.hash(&mut hasher);
            for value in [
                bounds.min.x,
                bounds.min.y,
                bounds.min.z,
                bounds.max.x,
                bounds.max.y,
                bounds.max.z,
            ] {
                value.to_bits().hash(&mut hasher);
            }
        }
        None => false.hash(&mut hasher),
    }
    for (item, (mesh_ok, _)) in draw_items.iter().zip(valid_items.iter()) {
        mesh_ok.hash(&mut hasher);
        item.mesh.key().hash(&mut hasher);
        for value in item.model.to_cols_array() {
            value.to_bits().hash(&mut hasher);
        }
    }
    // 1 = la sub-malla proyecta sombra (Opaque/Mask), 0 = Blend omitida.
    shadow_flags.hash(&mut hasher);
    hasher.finish()
}

/// Plan de un slot de sombra para este frame (4e revisión): su matriz
/// de luz, la huella con la que quedaría grabado y si el pase debe
/// regrabarse (huella distinta a la guardada para este frame en
/// vuelo, o nunca grabado).
struct ShadowSlotPlan {
    slot: usize,
    matrix: Mat4,
    fingerprint: u64,
    needs_record: bool,
}

impl Renderer {
    pub fn new(
        ctx: Arc<Context>,
        width: u32,
        height: u32,
        flip_winding: bool,
        no_helpers: bool,
        no_grid: bool,
        no_vsync: bool,
    ) -> Result<Self> {
        Self::new_inner(
            ctx,
            width,
            height,
            flip_winding,
            no_helpers,
            no_grid,
            no_vsync,
            false,
        )
    }

    /// Sin swapchain ni superficie (D80): el frame se dibuja a una imagen
    /// offscreen con `render_offscreen`. El formato de color es
    /// `R8G8B8A8_SRGB` (sin swap R/B al leer a CPU: medido, el camino BGRA
    /// por píxel costaba ~90 ms/frame en debug a 980x780, D82); si el
    /// dispositivo no lo soporta como destino de render,
    /// `render_offscreen` falla con un error claro.
    pub fn new_headless(
        ctx: Arc<Context>,
        width: u32,
        height: u32,
        flip_winding: bool,
        no_helpers: bool,
        no_grid: bool,
    ) -> Result<Self> {
        Self::new_inner(
            ctx,
            width,
            height,
            flip_winding,
            no_helpers,
            no_grid,
            true,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)] // modos de construcción, igual que `new`
    fn new_inner(
        ctx: Arc<Context>,
        width: u32,
        height: u32,
        flip_winding: bool,
        no_helpers: bool,
        no_grid: bool,
        no_vsync: bool,
        headless: bool,
    ) -> Result<Self> {
        let swapchain_loader = swapchain::Device::new(&ctx.instance, &ctx.device);

        // SAFETY: pool de la familia validada; RESET_COMMAND_BUFFER por frame.
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(ctx.queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool = unsafe { ctx.device.create_command_pool(&pool_info, None)? };

        let allocate_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(FRAMES_IN_FLIGHT as u32);
        // SAFETY: `allocate_info` válida y pool vivo.
        let command_buffers = unsafe { ctx.device.allocate_command_buffers(&allocate_info)? };

        let semaphore_info = vk::SemaphoreCreateInfo::default();
        let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
        let mut fences = Vec::with_capacity(FRAMES_IN_FLIGHT);
        let mut acquire_semaphores = Vec::with_capacity(FRAMES_IN_FLIGHT);
        for _ in 0..FRAMES_IN_FLIGHT {
            // SAFETY: estructuras por defecto válidas.
            unsafe {
                fences.push(ctx.device.create_fence(&fence_info, None)?);
                acquire_semaphores.push(ctx.device.create_semaphore(&semaphore_info, None)?);
            }
        }

        let (bundle, format, extent) = if headless {
            (
                None,
                vk::Format::R8G8B8A8_SRGB,
                vk::Extent2D {
                    width: width.max(1),
                    height: height.max(1),
                },
            )
        } else {
            let bundle = create_bundle(
                &ctx,
                &swapchain_loader,
                width,
                height,
                vk::SwapchainKHR::null(),
                no_vsync,
            )?;
            let format = bundle.format;
            let extent = bundle.extent;
            (Some(bundle), format, extent)
        };
        let depth_format = choose_depth_format(&ctx)?;
        let mut allocator = GpuAllocator::new(&ctx)?;
        // La escena se renderiza a un destino HDR (RGBA16F); los pipelines de
        // escena usan ese formato. La salida final sRGB se obtiene por tonemap.
        const SCENE_FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;
        let pipeline = CubePipeline::new(&ctx, SCENE_FORMAT, depth_format, flip_winding)?;
        let grid_pipeline =
            GridPipeline::new(&ctx, SCENE_FORMAT, depth_format, pipeline.descriptor_layout)?;
        let background_pipeline =
            BackgroundPipeline::new(&ctx, SCENE_FORMAT, depth_format, pipeline.descriptor_layout)?;
        let line_pipeline =
            LinePipeline::new(&ctx, SCENE_FORMAT, depth_format, pipeline.descriptor_layout)?;
        let picking_pipeline = PickingPipeline::new(
            &ctx,
            PICKING_FORMAT,
            depth_format,
            pipeline.descriptor_layout,
            true,
        )?;
        // Variante sin test de profundidad para la silueta perpetua (D94):
        // dibuja la entidad seleccionada entera aunque esté tapada.
        let picking_pipeline_flat = PickingPipeline::new(
            &ctx,
            PICKING_FORMAT,
            vk::Format::UNDEFINED,
            pipeline.descriptor_layout,
            false,
        )?;
        let composite_pipeline = CompositePipeline::new(&ctx, format)?;
        let tonemap_pipeline = TonemapPipeline::new(&ctx, format)?;
        let ui_pipeline = UiPipeline::new(&ctx, format, depth_format)?;
        let ui3d_pipeline = Ui3dPipeline::new(&ctx, SCENE_FORMAT, depth_format)?;
        // Pool compartido por los dos sets de UI (D134): el 2D usa atlas
        // (imagen + sampler); el 3D usa el mismo atlas y un UBO con view_proj.
        let ui_pool_sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(2),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(2),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1),
        ];
        let ui_pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(2)
            .pool_sizes(&ui_pool_sizes)
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET);
        // SAFETY: estructura válida; el pool se destruye antes que el device.
        let ui_pool = unsafe { ctx.device.create_descriptor_pool(&ui_pool_info, None)? };
        let ui_layouts = [ui_pipeline.set_layout, ui3d_pipeline.set_layout];
        let ui_allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(ui_pool)
            .set_layouts(&ui_layouts);
        // SAFETY: pool y layouts vivos; se piden dos sets.
        let ui_sets = unsafe { ctx.device.allocate_descriptor_sets(&ui_allocate)? };
        let (ui_set, ui3d_set) = (ui_sets[0], ui_sets[1]);
        let ui_sampler = create_sampler(&ctx, false, 1, TextureWrapMode::Repeat)?;
        // UBO `view_proj` de la UI diegética (D134): Mat4 de 64 B mapeado y
        // reescrito cada frame. Los bindings 0/1 (atlas) se escriben en
        // `ensure_ui_atlas` cuando existe la textura.
        let ui3d_ubo = allocator.create_buffer(
            std::mem::size_of::<Mat4>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let ui3d_ubo_info = vk::DescriptorBufferInfo::default()
            .buffer(ui3d_ubo.buffer)
            .offset(0)
            .range(std::mem::size_of::<Mat4>() as u64);
        let ui3d_ubo_write = vk::WriteDescriptorSet::default()
            .dst_set(ui3d_set)
            .dst_binding(2)
            .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
            .buffer_info(slice::from_ref(&ui3d_ubo_info));
        // SAFETY: set y buffer vivos; actualización síncrona.
        unsafe {
            ctx.device
                .update_descriptor_sets(slice::from_ref(&ui3d_ubo_write), &[]);
        }

        let vertex_buffer = upload_vertices(&ctx, &mut allocator, &cube_vertices())?;
        let cube_indices_u32: Vec<u32> = cube_indices().iter().map(|&i| i as u32).collect();
        let index_buffer = upload_u32_indices(&ctx, &mut allocator, &cube_indices_u32)?;
        let line_vertices = grid_and_gizmo_vertices();
        let line_vertex_count = line_vertices.len();
        let line_vertex_buffer = upload_line_vertices(&ctx, &mut allocator, &line_vertices)?;

        // Descriptor pool + sets + UBO por frame en vuelo + materiales.
        const MAX_MATERIALS: u32 = 256;
        let pool_sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(FRAMES_IN_FLIGHT as u32 + MAX_MATERIALS),
            // Una imagen de sombras por slot y frame en vuelo (4e revisión).
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(
                    5 * MAX_MATERIALS + (FRAMES_IN_FLIGHT * MAX_SHADOW_LIGHTS) as u32,
                ),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(MAX_MATERIALS + FRAMES_IN_FLIGHT as u32),
            // IBL set (B.1): 3 sampled images + 1 sampler.
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(3),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(1),
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets((FRAMES_IN_FLIGHT as u32) + MAX_MATERIALS + 1)
            .pool_sizes(&pool_sizes)
            // Necesario para liberar sets de materiales recogidos (3c.5).
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET);
        // SAFETY: estructura válida; el pool se destruye antes que el device.
        let descriptor_pool = unsafe { ctx.device.create_descriptor_pool(&pool_info, None)? };

        let layouts = [pipeline.descriptor_layout; FRAMES_IN_FLIGHT];
        let allocate_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&layouts);
        // SAFETY: el pool y el layout siguen vivos; se piden exactamente N sets.
        let descriptor_sets = unsafe { ctx.device.allocate_descriptor_sets(&allocate_info)? };

        // Set 1: material (imagen + sampler).
        let material_layouts = [pipeline.material_layout];
        let material_allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&material_layouts);
        // SAFETY: pool y layout vivos; se pide un set.
        let material_set = unsafe { ctx.device.allocate_descriptor_sets(&material_allocate)?[0] };

        // Set 2: IBL.
        let ibl_layouts = [pipeline.ibl_layout];
        let ibl_allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&ibl_layouts);
        let ibl_set = unsafe { ctx.device.allocate_descriptor_sets(&ibl_allocate)?[0] };
        assert!(ibl_set != vk::DescriptorSet::null());

        // Set de composición del contorno (D87/D92): escena + máscara +
        // depth, sin sampler (texelFetch), en un pool propio para no comer
        // capacidad al pool de materiales. Se actualiza en cada render.
        let composite_pool_sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::SAMPLED_IMAGE)
            .descriptor_count(2)];
        let composite_pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&composite_pool_sizes)
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET);
        // SAFETY: estructura válida.
        let composite_pool = unsafe {
            ctx.device
                .create_descriptor_pool(&composite_pool_info, None)?
        };
        let composite_layouts = [composite_pipeline.set_layout];
        let composite_allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(composite_pool)
            .set_layouts(&composite_layouts);
        // SAFETY: pool y layout vivos; se pide un set.
        let composite_set = unsafe { ctx.device.allocate_descriptor_sets(&composite_allocate)?[0] };

        // Set de tonemap (D fase 1): imagen HDR + sampler.
        let tonemap_pool_sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(FRAMES_IN_FLIGHT as u32),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(FRAMES_IN_FLIGHT as u32),
        ];
        let tonemap_pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(FRAMES_IN_FLIGHT as u32)
            .pool_sizes(&tonemap_pool_sizes)
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET);
        let tonemap_pool = unsafe {
            ctx.device
                .create_descriptor_pool(&tonemap_pool_info, None)?
        };
        let tonemap_layouts = [tonemap_pipeline.set_layout; FRAMES_IN_FLIGHT];
        let tonemap_allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(tonemap_pool)
            .set_layouts(&tonemap_layouts);
        let tonemap_sets = unsafe { ctx.device.allocate_descriptor_sets(&tonemap_allocate)? };
        let tonemap_sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let tonemap_sampler = unsafe { ctx.device.create_sampler(&tonemap_sampler_info, None)? };

        let mut uniform_buffers = Vec::with_capacity(FRAMES_IN_FLIGHT);
        for _ in 0..FRAMES_IN_FLIGHT {
            uniform_buffers.push(allocator.create_buffer(
                CameraUniform::SIZE as u64,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
            )?);
        }

        // Mapa de sombras (D75): una imagen por frame en vuelo, creada una vez,
        // inicializada a SHADER_READ_ONLY con fondo 1.0 y destruida al cerrar.
        let shadow_format = vk::Format::D32_SFLOAT;
        // SAFETY: consulta de propiedades de formato con dispositivo válido.
        let shadow_features = unsafe {
            ctx.instance
                .get_physical_device_format_properties(ctx.physical_device, shadow_format)
                .optimal_tiling_features
        };
        let needed = vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT
            | vk::FormatFeatureFlags::SAMPLED_IMAGE;
        if !shadow_features.contains(needed) {
            return Err(RhiError::MissingRequirement(format!(
                "D32_SFLOAT con features {shadow_features:?} no soporta {needed:?} para el mapa de sombras"
            )));
        }
        // Mapas de sombras BAJO DEMANDA (4e revisión, D105): al
        // arrancar solo existen los del slot 0 (2 imágenes × 64 MiB =
        // 128 MiB, como antes del 4e). Los slots 1..3 se crean la
        // primera vez que una lista de luces los necesita
        // (`ensure_shadow_maps`), nunca por adelantado: con una luz
        // el coste de memoria es el histórico y con cuatro llega a
        // los 512 MiB del peor caso.
        let mut shadow_images: [Vec<Option<DepthImage>>; MAX_SHADOW_LIGHTS] =
            std::array::from_fn(|_| Vec::with_capacity(FRAMES_IN_FLIGHT));
        for _ in 0..FRAMES_IN_FLIGHT {
            let image = create_depth_with_usage(
                &ctx,
                &mut allocator,
                shadow_format,
                vk::Extent2D {
                    width: SHADOW_MAP_SIZE,
                    height: SHADOW_MAP_SIZE,
                },
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                    | vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::TRANSFER_SRC,
            )?;
            init_shadow_layout(&ctx, command_pool, &image)?;
            shadow_images[0].push(Some(image));
        }
        let shadow_sampler = create_shadow_sampler(&ctx)?;

        // Actualizamos los descriptor sets con el UBO y los mapas de
        // sombras de cada frame (set 0: binding 0 UBO, 1/3/4/5 imágenes
        // de los slots 0..3, 2 sampler de comparación). Los slots sin
        // uso enlazan la imagen del slot 0 de ese frame: descriptor
        // válido siempre, sin muestrear (el shader no entra en ellos).
        let buffer_infos: Vec<vk::DescriptorBufferInfo> = uniform_buffers
            .iter()
            .map(|buffer| {
                vk::DescriptorBufferInfo::default()
                    .buffer(buffer.buffer)
                    .offset(0)
                    .range(CameraUniform::SIZE as u64)
            })
            .collect();
        // Infos por frame y slot; los slots aún no creados enlazan la
        // imagen del slot 0 de ese frame (descriptor válido siempre).
        let shadow_image_infos: Vec<Vec<vk::DescriptorImageInfo>> = (0..FRAMES_IN_FLIGHT)
            .map(|frame| {
                shadow_images
                    .iter()
                    .map(|slot| {
                        let image = slot
                            .get(frame)
                            .and_then(|image| image.as_ref())
                            .unwrap_or_else(|| {
                                shadow_images[0][frame].as_ref().expect("mapa del slot 0")
                            });
                        vk::DescriptorImageInfo::default()
                            .image_view(image.view)
                            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    })
                    .collect()
            })
            .collect();
        let shadow_sampler_infos: Vec<vk::DescriptorImageInfo> = (0..FRAMES_IN_FLIGHT)
            .map(|_| vk::DescriptorImageInfo::default().sampler(shadow_sampler))
            .collect();
        let mut writes: Vec<vk::WriteDescriptorSet> = descriptor_sets
            .iter()
            .zip(buffer_infos.iter())
            .map(|(set, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(*set)
                    .dst_binding(0)
                    .dst_array_element(0)
                    .descriptor_count(1)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .buffer_info(slice::from_ref(info))
            })
            .collect();
        // Bindings de imagen por slot: 1, 3, 4, 5 (el 2 es el sampler).
        let slot_bindings = [1u32, 3, 4, 5];
        for (i, set) in descriptor_sets.iter().enumerate() {
            for (slot, binding) in slot_bindings.iter().enumerate() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(*binding)
                        .dst_array_element(0)
                        .descriptor_count(1)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(slice::from_ref(&shadow_image_infos[i][slot])),
                );
            }
            writes.push(
                vk::WriteDescriptorSet::default()
                    .dst_set(*set)
                    .dst_binding(2)
                    .dst_array_element(0)
                    .descriptor_count(1)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .image_info(slice::from_ref(&shadow_sampler_infos[i])),
            );
        }
        // SAFETY: sets, buffers, imágenes y sampler vivos; actualización síncrona.
        unsafe { ctx.device.update_descriptor_sets(&writes, &[]) };

        // Almacenes GPU (D54/D55): se crean antes de insertar los recursos.
        let mut meshes: Cache<MeshKey, GpuMesh> = Cache::new(FRAMES_IN_FLIGHT as u64);
        let mut materials: Cache<MaterialKey, GpuMaterial> = Cache::new(FRAMES_IN_FLIGHT as u64);
        let mut textures: Cache<TextureKey, Texture> = Cache::new(FRAMES_IN_FLIGHT as u64);

        // Textura procedural 256x256 + textura blanca 1x1 + sampler.
        let default_texture = textures.insert(
            TextureKey {
                hash: content_hash(&procedural_pixels(256)),
                srgb: true,
            },
            create_texture(
                &ctx,
                &mut allocator,
                256,
                256,
                &procedural_pixels(256),
                vk::Format::R8G8B8A8_SRGB,
            )?,
            0,
        );
        // Blanco sRGB 1x1: fallback de albedo (color).
        let white_texture = textures.insert(
            texture_key(&[255, 255, 255, 255]),
            create_texture(
                &ctx,
                &mut allocator,
                1,
                1,
                &[255, 255, 255, 255],
                vk::Format::R8G8B8A8_SRGB,
            )?,
            0,
        );
        // Fallbacks de datos: UNORM para que el shader reciba los valores
        // tal cual (sin conversión sRGB) y con clave lineal para no colisionar
        // en caché con texturas de color de los mismos bytes.
        let white_linear_texture = textures.insert(
            linear_texture_key(&[255, 255, 255, 255]),
            create_texture(
                &ctx,
                &mut allocator,
                1,
                1,
                &[255, 255, 255, 255],
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        let normal_texture = textures.insert(
            linear_texture_key(&[128, 128, 255, 255]),
            create_texture(
                &ctx,
                &mut allocator,
                1,
                1,
                &[128, 128, 255, 255],
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        let black_texture = textures.insert(
            linear_texture_key(&[0, 0, 0, 255]),
            create_texture(
                &ctx,
                &mut allocator,
                1,
                1,
                &[0, 0, 0, 255],
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        // MR por defecto dieléctrico: metallic=0 evita que el cubo se vea
        // casi negro por reflejar todo el entorno como metal.
        let default_mr_texture = textures.insert(
            linear_texture_key(&DEFAULT_MR_PIXEL),
            create_texture(
                &ctx,
                &mut allocator,
                1,
                1,
                &DEFAULT_MR_PIXEL,
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        // IBL (B.1): sampler clamp-to-edge linear.
        let ibl_sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .anisotropy_enable(false)
            .max_anisotropy(1.0)
            .mip_lod_bias(0.0)
            .min_lod(0.0)
            .max_lod(100.0);
        let ibl_sampler = unsafe { ctx.device.create_sampler(&ibl_sampler_info, None)? };
        assert!(ibl_sampler != vk::Sampler::null());

        // Entorno IBL real (fase 3a): cielo equirectangular + irradiancia +
        // BRDF LUT split-sum, generados en CPU una sola vez.
        let sky_pixels = crate::ibl::sky_equirect(256, 128);
        let fallback_cubemap = textures.insert(
            TextureKey {
                hash: content_hash(&sky_pixels),
                srgb: false,
            },
            create_texture(
                &ctx,
                &mut allocator,
                256,
                128,
                &sky_pixels,
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        let irradiance_pixels = crate::ibl::irradiance_equirect(64, 32);
        let irradiance_texture = textures.insert(
            TextureKey {
                hash: content_hash(&irradiance_pixels),
                srgb: false,
            },
            create_texture(
                &ctx,
                &mut allocator,
                64,
                32,
                &irradiance_pixels,
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );
        let brdf_pixels = crate::ibl::brdf_lut(128, 128);
        let brdf_lut = textures.insert(
            TextureKey {
                hash: content_hash(&brdf_pixels),
                srgb: false,
            },
            create_texture(
                &ctx,
                &mut allocator,
                128,
                128,
                &brdf_pixels,
                vk::Format::R8G8B8A8_UNORM,
            )?,
            0,
        );

        let fallback_view = textures
            .get(&fallback_cubemap)
            .expect("fallback cubemap")
            .view;
        let irradiance_view = textures.get(&irradiance_texture).expect("irradiance").view;
        let brdf_view = textures.get(&brdf_lut).expect("brdf lut").view;
        let ibl_image_info = vk::DescriptorImageInfo::default()
            .image_view(irradiance_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ibl_prefilter_info = vk::DescriptorImageInfo::default()
            .image_view(fallback_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ibl_brdf_info = vk::DescriptorImageInfo::default()
            .image_view(brdf_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ibl_sampler_image_info = vk::DescriptorImageInfo::default().sampler(ibl_sampler);
        let ibl_writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(ibl_set)
                .dst_binding(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ibl_image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(ibl_set)
                .dst_binding(1)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ibl_prefilter_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(ibl_set)
                .dst_binding(2)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ibl_brdf_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(ibl_set)
                .dst_binding(3)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&ibl_sampler_image_info)),
        ];
        unsafe { ctx.device.update_descriptor_sets(&ibl_writes, &[]) };

        let anisotropy = ctx.anisotropy_supported && ctx.anisotropy_enabled;
        // Un único sampler para todas las texturas: max_lod cubre la textura
        // máxima que admite el cargador (8192 px/lado -> 14 niveles,
        // gn-assets MAX_TEXTURE_SIDE). Vulkan limita al último nivel existente
        // de cada textura, así que la blanca 1x1 (1 nivel) no se ve afectada.
        let sampler = create_sampler(
            &ctx,
            anisotropy,
            mip_level_count(8192, 8192),
            TextureWrapMode::Repeat,
        )?;
        let sampler_clamp = create_sampler(
            &ctx,
            anisotropy,
            mip_level_count(8192, 8192),
            TextureWrapMode::Clamp,
        )?;
        info!(
            "sampler: linear, mipmap_linear, repeat, anisotropía={}",
            anisotropy
        );
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(
                textures
                    .get(&default_texture)
                    .expect("textura procedural")
                    .view,
            )
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let normal_view = textures.get(&normal_texture).expect("normal fallback").view;
        let default_mr_view = textures.get(&default_mr_texture).expect("mr fallback").view;
        let white_linear_view = textures
            .get(&white_linear_texture)
            .expect("white linear fallback")
            .view;
        let black_view = textures.get(&black_texture).expect("black fallback").view;
        let normal_info = vk::DescriptorImageInfo::default()
            .image_view(normal_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let mr_info = vk::DescriptorImageInfo::default()
            .image_view(default_mr_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let emissive_info = vk::DescriptorImageInfo::default()
            .image_view(black_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ao_info = vk::DescriptorImageInfo::default()
            .image_view(white_linear_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        // El material por defecto usa una spec/gloss neutra (blanca) y modo
        // metallic/roughness; la textura se comparte con el fallback AO.
        let specular_info = vk::DescriptorImageInfo::default()
            .image_view(white_linear_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler_info = vk::DescriptorImageInfo::default().sampler(sampler);
        let default_material_params = MaterialUniform {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            emissive_factor: [0.0, 0.0, 0.0, 1.0],
            specular_factor: [0.04, 0.04, 0.04, 0.0],
            glossiness_factor: 1.0,
            padding: [0.0; 3],
        };
        let mut default_material_ubo = allocator.create_buffer(
            MaterialUniform::SIZE as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        allocator.write_bytes(
            &mut default_material_ubo,
            bytemuck::bytes_of(&default_material_params),
        )?;
        let default_material_ubo_info = vk::DescriptorBufferInfo::default()
            .buffer(default_material_ubo.buffer)
            .offset(0)
            .range(MaterialUniform::SIZE as u64);
        let material_writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(0)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(1)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&normal_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(2)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&mr_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(3)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&emissive_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(4)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(5)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(6)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(slice::from_ref(&default_material_ubo_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(material_set)
                .dst_binding(7)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&specular_info)),
        ];
        // SAFETY: set, imagen y sampler vivos; actualización síncrona.
        unsafe { ctx.device.update_descriptor_sets(&material_writes, &[]) };

        let mut depths = Vec::with_capacity(FRAMES_IN_FLIGHT);
        for _ in 0..FRAMES_IN_FLIGHT {
            depths.push(create_depth(&ctx, &mut allocator, depth_format, extent)?);
        }

        // Pipeline solo de profundidad del pase de sombras (D74).
        let shadow_pipeline = ShadowPipeline::new(&ctx, shadow_format)?;

        // El cubo y el material procedural también viven en los almacenes.
        let cube_vertices_data = cube_vertices();
        let cube_bounds = Aabb::from_points(
            cube_vertices_data.iter().map(|v| Vec3::from(v.position)),
        )
        .unwrap_or(Aabb {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        });
        let cube_mesh = meshes
            .insert(
                cube_mesh_key(),
                GpuMesh {
                    vertex: vertex_buffer,
                    index: index_buffer,
                    index_count: cube_indices().len() as u32,
                    bounds: cube_bounds,
                    sub_meshes: Vec::new(),
                    materials: Vec::new(),
                },
                0,
            )
            .cast::<Mesh>();
        let default_material = materials
            .insert(
                MaterialKey {
                    texture: TextureKey {
                        hash: content_hash(&procedural_pixels(256)),
                        srgb: true,
                    },
                    color: [
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                    ],
                    wrap_mode: TextureWrapMode::Repeat,
                    alpha_mode: AlphaMode::Opaque,
                    alpha_cutoff_bits: 0.5f32.to_bits(),
                    metallic_factor_bits: 1.0f32.to_bits(),
                    roughness_factor_bits: 1.0f32.to_bits(),
                    normal_scale_bits: 1.0f32.to_bits(),
                    double_sided: false,
                    emissive_texture: linear_texture_key(&[0, 0, 0, 255]),
                    emissive_factor_bits: [0u32; 3],
                    emissive_strength_bits: 0,
                    spec_gloss: false,
                    specular_factor_bits: [0.04f32.to_bits(); 3],
                    glossiness_factor_bits: 1.0f32.to_bits(),
                    specular_glossiness_texture: linear_texture_key(&[255, 255, 255, 255]),
                },
                GpuMaterial {
                    set: material_set,
                    material_ubo: None,
                    color: [1.0, 1.0, 1.0, 1.0],
                    wrap_mode: TextureWrapMode::Repeat,
                    uv_tiling: [1.0, 1.0],
                    uv_offset: [0.0, 0.0],
                    uv_rotation: 0.0,
                    alpha_mode: AlphaMode::Opaque,
                    alpha_cutoff: 0.5,
                    texture: default_texture.clone(),
                    normal_texture: normal_texture.clone(),
                    mr_texture: default_mr_texture.clone(),
                    emissive_texture: black_texture.clone(),
                    occlusion_strength: 1.0,
                    normal_scale: 1.0,
                    double_sided: false,
                    metallic_factor: 1.0,
                    roughness_factor: 1.0,
                    ao_texture: white_linear_texture.clone(),
                },
                0,
            )
            .cast::<Material>();
        info!(
            "mallas: evento=inicio vivas={} en_cola={} bytes={}",
            meshes.stats().alive,
            meshes.stats().retired,
            allocator.allocated_bytes()
        );

        let ibl_layout_handle = pipeline.ibl_layout;

        Ok(Self {
            ctx,
            swapchain_loader,
            bundle,
            offscreen: None,
            offscreen_depths: Vec::new(),
            format,
            depth_format,
            extent,
            command_pool,
            command_buffers,
            pipeline,
            grid_pipeline,
            background_pipeline,
            line_pipeline,
            picking_pipeline,
            picking_pipeline_flat,
            picking_target: None,
            picking_depths: Vec::new(),
            composite_pipeline,
            composite_set,
            composite_pool,
            composite_target: None,
            scene_hdr_targets: (0..FRAMES_IN_FLIGHT).map(|_| None).collect(),
            tonemap_pipeline,
            tonemap_pool,
            tonemap_sets,
            tonemap_sampler,
            exposure: 1.0,
            descriptor_pool,
            descriptor_sets,
            uniform_buffers,
            meshes,
            materials,
            textures,
            cube_mesh,
            default_material,
            default_texture,
            white_texture,
            white_linear_texture,
            normal_texture,
            black_texture,
            default_mr_texture,
            default_material_ubo: Some(default_material_ubo),
            ibl_layout: ibl_layout_handle,
            ibl_set,
            ibl_sampler,
            brdf_lut,
            fallback_cubemap,
            irradiance_texture,
            warned_invalid: HashSet::new(),
            frame_counter: 0,
            sampler,
            sampler_clamp,
            line_vertex_buffer: Some(line_vertex_buffer),
            line_vertex_count,
            ui_pipeline,
            ui3d_pipeline,
            ui_pool,
            ui_set,
            ui3d_set,
            ui3d_ubo: Some(ui3d_ubo),
            ui_sampler,
            ui_atlas: UiAtlas::new(),
            ui_texture: None,
            ui_items: Vec::new(),
            ui_vertex_buffers: (0..FRAMES_IN_FLIGHT).map(|_| None).collect(),
            ui_vertex_count: 0,
            ui3d_vertices: Vec::new(),
            ui3d_vertex_buffers: (0..FRAMES_IN_FLIGHT).map(|_| None).collect(),
            ui3d_vertex_count: 0,
            depths,
            shadow_images,
            shadow_pipeline,
            shadow_sampler,
            shadows_enabled: true,
            shadow_pcf_radius: 2,
            shadow_spread: 2.0,
            fences,
            acquire_semaphores,
            allocator,
            frame_index: 0,
            needs_recreate: false,
            old_retired: false,
            no_helpers,
            pbr_enabled: true,
            no_grid,
            no_vsync,
            near: NEAR,
            last_acquire_ms: 0.0,
            // Defecto histórico (antes de 4e): una luz blanca de 0.85
            // en (0.4,-1,0.3) con sombra, para quien renderice sin
            // llamar nunca a `set_light(s)`.
            lights: vec![LightData {
                direction: [0.4, -1.0, 0.3],
                color: [1.0, 1.0, 1.0],
                intensity: 0.85,
                casts_shadow: true,
                ..LightData::default()
            }],
            ambient: DEFAULT_AMBIENT,
            lights_overflow_warned: false,
            shadow_overflow_warned: false,
            shadow_passes: std::cell::Cell::new(0),
            shadow_cache: [[None; FRAMES_IN_FLIGHT]; MAX_SHADOW_LIGHTS],
        })
    }

    /// Número de mapas de sombras creados hasta ahora (4e revisión):
    /// 2 por cada slot de sombra que alguna lista de luces ha usado
    /// ya (slot 0 siempre). Cada mapa ocupa 64 MiB (4096² D32).
    pub fn allocated_shadow_maps(&self) -> usize {
        self.shadow_images
            .iter()
            .map(|slot| slot.iter().filter(|image| image.is_some()).count())
            .sum()
    }

    /// Pases de sombras grabados en total (4e revisión): la métrica
    /// con la que se prueba que la caché no repite pases sin cambios.
    pub fn shadow_passes_recorded(&self) -> u64 {
        self.shadow_passes.get()
    }

    /// Bytes vivos del allocator GPU (5h): la línea base con la que
    /// se compara que crear/eliminar no deja memoria sin liberar.
    pub fn allocated_bytes(&self) -> u64 {
        self.allocator.allocated_bytes()
    }

    /// Crea los mapas de los slots de sombra que falten para cubrir
    /// `slots_needed` (4e revisión, bajo demanda): con 1 luz con
    /// sombra no crea nada nuevo (128 MiB históricos: los 2 del
    /// slot 0); con 2 crea el slot 1 (256 MiB en total); el máximo
    /// son 4 slots (512 MiB). Al crear espera al dispositivo y
    /// actualiza los bindings de esos slots en ambos descriptor sets
    /// de frame; los slots ya creados no se tocan ni se liberan
    /// nunca hasta el cierre (el coste se paga una vez por máximo
    /// alcanzado en la vida del renderer).
    fn ensure_shadow_maps(&mut self, slots_needed: usize) -> Result<()> {
        let needed = slots_needed.clamp(1, MAX_SHADOW_LIGHTS);
        let missing: Vec<usize> = (0..needed)
            .filter(|slot| self.shadow_images[*slot].len() < FRAMES_IN_FLIGHT)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        // Sin submits en vuelo antes de tocar descriptores e imágenes.
        unsafe {
            self.ctx.device.device_wait_idle()?;
        }
        let shadow_format = vk::Format::D32_SFLOAT;
        for slot in &missing {
            while self.shadow_images[*slot].len() < FRAMES_IN_FLIGHT {
                let image = create_depth_with_usage(
                    &self.ctx,
                    &mut self.allocator,
                    shadow_format,
                    vk::Extent2D {
                        width: SHADOW_MAP_SIZE,
                        height: SHADOW_MAP_SIZE,
                    },
                    vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                        | vk::ImageUsageFlags::SAMPLED
                        | vk::ImageUsageFlags::TRANSFER_SRC,
                )?;
                init_shadow_layout(&self.ctx, self.command_pool, &image)?;
                self.shadow_images[*slot].push(Some(image));
            }
        }
        // Actualizar los bindings de los slots creados en los dos sets.
        let slot_bindings = [1u32, 3, 4, 5];
        // Primero todas las infos (los writes prestan de ellas).
        let mut infos: Vec<vk::DescriptorImageInfo> = Vec::new();
        for (frame, _) in self.descriptor_sets.iter().enumerate() {
            for slot in &missing {
                infos.push(
                    vk::DescriptorImageInfo::default()
                        .image_view(
                            self.shadow_images[*slot][frame]
                                .as_ref()
                                .expect("mapa recién creado")
                                .view,
                        )
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
                );
            }
        }
        let mut writes: Vec<vk::WriteDescriptorSet> = Vec::new();
        let mut info_index = 0usize;
        for set in self.descriptor_sets.iter() {
            for slot in &missing {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(slot_bindings[*slot])
                        .dst_array_element(0)
                        .descriptor_count(1)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(slice::from_ref(&infos[info_index])),
                );
                info_index += 1;
            }
        }
        // SAFETY: sets e imágenes vivos; sin submits en vuelo tras el wait.
        unsafe {
            self.ctx.device.update_descriptor_sets(&writes, &[]);
        }
        Ok(())
    }

    /// Fija la lista completa de luces direccionales (4e, D105) y el
    /// ambiente (que se suma una sola vez, no por luz). Se usan como
    /// máximo las primeras `MAX_LIGHTS` (8) y proyectan
    /// sombra como máximo las 4 primeras marcadas: los excesos se
    /// recortan avisando una vez por racha en el log. Lista vacía =
    /// sin luz (el shader devuelve el albedo tal cual). Devuelve
    /// `true` si esta llamada emitió alguno de los dos avisos (los
    /// llamantes que renuevan la lista cada frame pueden ignorarlo).
    pub fn set_lights(&mut self, lights: &[LightData], ambient: f32) -> bool {
        let (prepared, overflow) = prepare_lights(lights);
        let mut warned = false;
        if overflow {
            if !self.lights_overflow_warned {
                warn!(
                    "luces: hay {} luces direccionales y el máximo es {}: se usan las primeras {} y el resto se ignora",
                    lights.len(),
                    MAX_LIGHTS,
                    MAX_LIGHTS
                );
                self.lights_overflow_warned = true;
                warned = true;
            }
        } else {
            self.lights_overflow_warned = false;
        }
        let (_, shadow_overflow) = shadow_slots(&prepared);
        if shadow_overflow {
            if !self.shadow_overflow_warned {
                warn!(
                    "luces: hay más de {} luces marcadas para proyectar sombra: solo proyectan las primeras {} y el resto ilumina sin sombra",
                    MAX_SHADOW_LIGHTS, MAX_SHADOW_LIGHTS
                );
                self.shadow_overflow_warned = true;
                warned = true;
            }
        } else {
            self.shadow_overflow_warned = false;
        }
        self.lights = prepared;
        self.ambient = ambient;
        warned
    }

    /// Una sola luz (compatibilidad con el camino anterior a 4e):
    /// equivale a `set_lights` con una luz marcada para sombra, o a
    /// la lista vacía si `enabled` es `false` (`--no-light`).
    pub fn set_light(
        &mut self,
        dir: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        ambient: f32,
        enabled: bool,
    ) {
        if enabled {
            self.set_lights(
                &[LightData {
                    direction: dir,
                    color,
                    intensity,
                    casts_shadow: true,
                    ..LightData::default()
                }],
                ambient,
            );
        } else {
            self.set_lights(&[], ambient);
        }
    }

    /// `--no-shadows`: apaga el pase de sombras y el muestreo (shadow = 1).
    pub fn set_shadows_enabled(&mut self, enabled: bool) {
        self.shadows_enabled = enabled;
    }

    /// Activa o desactiva la rejilla del mundo (D140: toggle
    /// `show_grid`). La rejilla se dibuja en el render si es `false`.
    pub fn set_no_grid(&mut self, no_grid: bool) {
        self.no_grid = no_grid;
    }

    /// Radio del kernel PCF (0 = sombra dura de 4c.2, hasta 3).
    pub fn set_shadow_pcf(&mut self, radius: u32) {
        self.shadow_pcf_radius = radius.min(3);
    }

    /// Separación entre taps del PCF en texels (1.0 = rejilla contigua).
    pub fn set_shadow_spread(&mut self, spread: f32) {
        self.shadow_spread = spread.clamp(1.0, 8.0);
    }

    pub fn last_acquire_ms(&self) -> f32 {
        self.last_acquire_ms
    }

    pub fn format(&self) -> vk::Format {
        self.format
    }

    /// Ajusta el plano near (p. ej. proporcional al radio del modelo).
    pub fn set_near(&mut self, near: f32) {
        self.near = near.max(1e-4);
    }

    /// Handle fuerte del cubo integrado (para la demo sin modelo).
    pub fn cube_mesh(&self) -> Handle<Mesh> {
        self.cube_mesh.clone()
    }

    /// Handle fuerte del material procedural por defecto.
    pub fn default_material(&self) -> Handle<Material> {
        self.default_material.clone()
    }

    /// Log de la línea base de asignaciones (antes de cargar el modelo) para
    /// comparar con el cierre en el test de 100 recargas.
    pub fn log_resource_baseline(&self) {
        self.log_resource_stats("base", 0, 0, 0);
    }

    /// Resuelve malla y material del frame. Un handle inválido se omite con un
    /// solo aviso por (tipo, índice, generación); nunca hay panic.
    fn resolve_items(&mut self, draw_items: &[DrawItem]) -> Vec<(bool, bool)> {
        draw_items
            .iter()
            .map(|item| {
                let mesh_ok = self.meshes.get_by_key(&item.mesh).is_some();
                if !mesh_ok {
                    let (index, generation) = item.mesh.key();
                    if self.warned_invalid.insert(("malla", index, generation)) {
                        warn!(
                            "malla inválida omitida: índice={index} generación={generation} (handle soltado u obsoleto)"
                        );
                    }
                }
                let material_ok = self.materials.get_by_key(&item.material).is_some();
                if !material_ok {
                    let (index, generation) = item.material.key();
                    if self.warned_invalid.insert(("material", index, generation)) {
                        warn!(
                            "material inválido omitido: índice={index} generación={generation} (handle soltado u obsoleto)"
                        );
                    }
                }
                (mesh_ok, material_ok)
            })
            .collect()
    }

    /// Recogida diferida de los tres almacenes. Nunca antes de FIF+1 frames;
    /// `device_wait_idle` refuerza la seguridad. Los materiales liberan su
    /// descriptor set (evita agotar el pool) y sueltan su textura, que se
    /// retirará en el siguiente `collect` si ya no hay materiales vivos.
    fn collect_resources(&mut self, frame_actual: u64) -> Result<()> {
        let before_meshes = self.meshes.stats();
        let before_materials = self.materials.stats();
        let before_textures = self.textures.stats();
        let meshes = self.meshes.collect(frame_actual);
        let materials = self.materials.collect(frame_actual);
        let textures = self.textures.collect(frame_actual);
        let retired = self.meshes.stats().retired != before_meshes.retired
            || self.materials.stats().retired != before_materials.retired
            || self.textures.stats().retired != before_textures.retired;
        let destroyed_meshes = meshes.len() as u64;
        let destroyed_materials = materials.len() as u64;
        let destroyed_textures = textures.len() as u64;
        if destroyed_meshes + destroyed_materials + destroyed_textures == 0 {
            if retired {
                self.log_resource_stats("soltar", 0, 0, 0);
            }
            return Ok(());
        }
        // SAFETY: retiro + FIF + 1 frames y wait_idle: ningún recurso recogido
        // está en uso por la GPU.
        unsafe { self.ctx.device.device_wait_idle()? };
        for material in materials {
            // SAFETY: set vivo, pool vivo, sin submits en vuelo.
            if let Err(err) = unsafe {
                self.ctx
                    .device
                    .free_descriptor_sets(self.descriptor_pool, &[material.set])
            } {
                error!("no se pudo liberar el descriptor set del material: {err}");
            }
            // Al caer `material`, suelta el handle fuerte de su textura.
        }
        for texture in textures {
            if let Err(err) = destroy_texture(&self.ctx, &mut self.allocator, texture) {
                error!("no se pudo liberar una textura recogida: {err}");
            }
        }
        for mesh in meshes {
            let index_result = self.allocator.destroy_buffer(mesh.index);
            let vertex_result = self.allocator.destroy_buffer(mesh.vertex);
            if let Err(err) = index_result.and(vertex_result) {
                error!("no se pudo liberar una malla recogida: {err}");
            }
        }
        self.log_resource_stats(
            "soltar",
            destroyed_meshes,
            destroyed_materials,
            destroyed_textures,
        );
        Ok(())
    }

    /// Contadores de los tres almacenes y bytes del allocator.
    fn log_resource_stats(&self, event: &str, dm: u64, dmat: u64, dtex: u64) {
        for (name, stats, destroyed) in [
            ("mallas", self.meshes.stats(), dm),
            ("materiales", self.materials.stats(), dmat),
            ("texturas", self.textures.stats(), dtex),
        ] {
            info!(
                "{name}: evento={event} vivas={} en_cola={} destruidas={destroyed} bytes={} inserted={} collected={} reutilizados={} revividos={}",
                stats.alive,
                stats.retired,
                self.allocator.allocated_bytes(),
                stats.total_inserted,
                stats.total_collected,
                stats.reused,
                stats.revived,
            );
        }
    }

    /// Sube una malla (pos+normal+uv, índices u32) y devuelve su handle fuerte.
    /// Activa o desactiva el sombreado PBR en vivo (D155).
    pub fn set_pbr_enabled(&mut self, enabled: bool) {
        self.pbr_enabled = enabled;
    }

    pub fn pbr_enabled(&self) -> bool {
        self.pbr_enabled
    }

    pub fn set_exposure(&mut self, exposure: f32) {
        self.exposure = exposure;
    }

    pub fn exposure(&self) -> f32 {
        self.exposure
    }

    /// Asocia materiales PBR a una malla ya subida (D155).
    pub fn set_mesh_materials(&mut self, mesh: Handle<Mesh>, materials: Vec<MaterialHandle>) {
        let mesh = mesh.cast::<GpuMesh>();
        if let Some(gpu_mesh) = self.meshes.get_mut(&mesh) {
            gpu_mesh.materials = materials;
        }
    }

    pub fn upload_mesh(
        &mut self,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        uvs: &[[f32; 2]],
        indices: &[u32],
    ) -> Result<Handle<Mesh>> {
        let mut bytes = Vec::with_capacity(positions.len() * 32);
        for i in 0..positions.len() {
            for v in positions[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for v in normals[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for v in uvs[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut key_bytes = bytes;
        for index in indices {
            key_bytes.extend_from_slice(&index.to_le_bytes());
        }
        let key = MeshKey {
            hash: content_hash(&key_bytes),
        };
        if let Some(handle) = self.meshes.hit(&key) {
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle.cast::<Mesh>());
        }
        let vertex_bytes_len = key_bytes.len() - indices.len() * 4;
        let vertex = upload_mesh_vertices(
            &self.ctx,
            &mut self.allocator,
            &key_bytes[..vertex_bytes_len],
        )?;
        let index = match upload_u32_indices(&self.ctx, &mut self.allocator, indices) {
            Ok(index) => index,
            Err(err) => {
                // Si falla el índice, no dejamos el vertex buffer colgado.
                let _ = self.allocator.destroy_buffer(vertex);
                return Err(err);
            }
        };
        let handle =
            self.meshes
                .insert(
                    key,
                    GpuMesh {
                        vertex,
                        index,
                        index_count: indices.len() as u32,
                        bounds: Aabb::from_points(positions.iter().map(|p| Vec3::from(*p)))
                            .unwrap_or(Aabb {
                                min: Vec3::ZERO,
                                max: Vec3::ZERO,
                            }),
                        sub_meshes: Vec::new(),
                        materials: Vec::new(),
                    },
                    self.frame_counter,
                )
                .cast::<Mesh>();
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube una malla con sub-mallas por material (D155) y devuelve su handle.
    pub fn upload_mesh_with_submeshes(
        &mut self,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        uvs: &[[f32; 2]],
        indices: &[u32],
        sub_meshes: &[SubMesh],
        materials: &[MaterialHandle],
    ) -> Result<Handle<Mesh>> {
        // Reutiliza la caché por geometría (misma clave que upload_mesh).
        let mut bytes = Vec::with_capacity(positions.len() * 32);
        for i in 0..positions.len() {
            for v in positions[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for v in normals[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for v in uvs[i] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut key_bytes = bytes;
        for index in indices {
            key_bytes.extend_from_slice(&index.to_le_bytes());
        }
        let key = MeshKey {
            hash: content_hash(&key_bytes),
        };
        if let Some(handle) = self.meshes.hit(&key) {
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle.cast::<Mesh>());
        }
        let vertex_bytes_len = key_bytes.len() - indices.len() * 4;
        let vertex = upload_mesh_vertices(
            &self.ctx,
            &mut self.allocator,
            &key_bytes[..vertex_bytes_len],
        )?;
        let index = match upload_u32_indices(&self.ctx, &mut self.allocator, indices) {
            Ok(index) => index,
            Err(err) => {
                let _ = self.allocator.destroy_buffer(vertex);
                return Err(err);
            }
        };
        let handle =
            self.meshes
                .insert(
                    key,
                    GpuMesh {
                        vertex,
                        index,
                        index_count: indices.len() as u32,
                        bounds: Aabb::from_points(positions.iter().map(|p| Vec3::from(*p)))
                            .unwrap_or(Aabb {
                                min: Vec3::ZERO,
                                max: Vec3::ZERO,
                            }),
                        sub_meshes: sub_meshes.to_vec(),
                        materials: materials.to_vec(),
                    },
                    self.frame_counter,
                )
                .cast::<Mesh>();
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube una textura RGBA8 de color (sRGB, con mipmaps) y devuelve su
    /// handle fuerte. Para mapas de datos (normal, MR, AO, emisiva) usa
    /// `upload_texture_linear`.
    pub fn upload_texture(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Handle<Texture>> {
        self.upload_texture_with_color_space(rgba, width, height, true)
    }

    /// Sube una textura RGBA8 de datos en espacio lineal (UNORM, con mipmaps)
    /// y devuelve su handle fuerte. Los datos (normales, metallic/roughness,
    /// oclusión, emisiva) no deben decodificarse como sRGB: el shader espera
    /// los valores lineales tal cual.
    pub fn upload_texture_linear(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Handle<Texture>> {
        self.upload_texture_with_color_space(rgba, width, height, false)
    }

    fn upload_texture_with_color_space(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        srgb: bool,
    ) -> Result<Handle<Texture>> {
        let key = if srgb {
            texture_key(rgba)
        } else {
            linear_texture_key(rgba)
        };
        if let Some(handle) = self.textures.hit(&key) {
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle);
        }
        let format = if srgb {
            vk::Format::R8G8B8A8_SRGB
        } else {
            vk::Format::R8G8B8A8_UNORM
        };
        let texture = create_texture(&self.ctx, &mut self.allocator, width, height, rgba, format)?;
        let handle = self.textures.insert(key, texture, self.frame_counter);
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube una textura ya comprimida (BC1/BC3/BC7) con mipmaps pre-generados
    /// y devuelve su handle fuerte.
    pub fn upload_texture_compressed(
        &mut self,
        data: &gn_core::compressed_texture::CompressedTextureData,
    ) -> Result<Handle<Texture>> {
        let key = TextureKey {
            hash: gn_core::store::content_hash(
                &data
                    .mips
                    .first()
                    .map(|mip| mip.data.as_slice())
                    .unwrap_or(&[]),
            ),
            srgb: true,
        };
        if let Some(handle) = self.textures.hit(&key) {
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle);
        }
        let texture = create_texture_compressed(&self.ctx, &mut self.allocator, data)?;
        let handle = self.textures.insert(key, texture, self.frame_counter);
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube un material (factor de color + textura base opcional RGBA8) y
    /// devuelve su handle fuerte. El material guarda un handle fuerte a su
    /// textura: la imagen/vista no se destruye mientras el material viva.
    pub fn upload_material(
        &mut self,
        color: [f32; 4],
        image: Option<(&[u8], u32, u32)>,
        wrap_mode: TextureWrapMode,
        uv_tiling: [f32; 2],
        uv_offset: [f32; 2],
        uv_rotation: f32,
    ) -> Result<MaterialHandle> {
        self.upload_material_with_alpha(
            color,
            image,
            AlphaMode::Opaque,
            0.5,
            wrap_mode,
            uv_tiling,
            uv_offset,
            uv_rotation,
        )
    }

    /// Sube un material con modo de alfa explícito (opaco, máscara o mezcla)
    /// y umbral de corte para `Mask`.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_material_with_alpha(
        &mut self,
        color: [f32; 4],
        image: Option<(&[u8], u32, u32)>,
        alpha_mode: AlphaMode,
        alpha_cutoff: f32,
        wrap_mode: TextureWrapMode,
        uv_tiling: [f32; 2],
        uv_offset: [f32; 2],
        uv_rotation: f32,
    ) -> Result<MaterialHandle> {
        let texture_key_value = match image {
            Some((rgba, _, _)) => texture_key(rgba),
            None => texture_key(&[255, 255, 255, 255]),
        };
        let key = MaterialKey {
            texture: texture_key_value,
            color: color.map(f32::to_bits),
            wrap_mode,
            alpha_mode,
            alpha_cutoff_bits: alpha_cutoff.to_bits(),
            metallic_factor_bits: 1.0f32.to_bits(),
            roughness_factor_bits: 1.0f32.to_bits(),
            normal_scale_bits: 1.0f32.to_bits(),
            double_sided: false,
            emissive_texture: linear_texture_key(&[0, 0, 0, 255]),
            emissive_factor_bits: [0u32; 3],
            emissive_strength_bits: 0,
            spec_gloss: false,
            specular_factor_bits: [0.04f32.to_bits(); 3],
            glossiness_factor_bits: 1.0f32.to_bits(),
            specular_glossiness_texture: linear_texture_key(&[255, 255, 255, 255]),
        };
        if let Some(handle) = self.materials.hit(&key) {
            if let Some(mat) = self.materials.get_mut(&handle) {
                mat.uv_tiling = uv_tiling;
                mat.uv_offset = uv_offset;
                mat.uv_rotation = uv_rotation;
            }
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle.cast::<Material>());
        }
        let texture = match image {
            Some((rgba, width, height)) => self.upload_texture(rgba, width, height)?,
            None => self.white_texture.clone(),
        };
        let view = self
            .textures
            .get(&texture)
            .expect("textura del material")
            .view;
        let set_layouts = [self.pipeline.material_layout];
        let allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool)
            .set_layouts(&set_layouts);
        // SAFETY: pool y layout vivos; hay capacidad para MAX_MATERIALS sets.
        let set = unsafe { self.ctx.device.allocate_descriptor_sets(&allocate)?[0] };
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler = match wrap_mode {
            TextureWrapMode::Repeat => self.sampler,
            TextureWrapMode::Clamp => self.sampler_clamp,
        };
        let sampler_info = vk::DescriptorImageInfo::default().sampler(sampler);
        let normal_view = self
            .textures
            .get(&self.normal_texture)
            .expect("normal fallback")
            .view;
        let default_mr_view = self
            .textures
            .get(&self.default_mr_texture)
            .expect("mr fallback")
            .view;
        let white_linear_view = self
            .textures
            .get(&self.white_linear_texture)
            .expect("white linear fallback")
            .view;
        let black_view = self
            .textures
            .get(&self.black_texture)
            .expect("black fallback")
            .view;
        let normal_info = vk::DescriptorImageInfo::default()
            .image_view(normal_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let mr_info = vk::DescriptorImageInfo::default()
            .image_view(default_mr_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let emissive_info = vk::DescriptorImageInfo::default()
            .image_view(black_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ao_info = vk::DescriptorImageInfo::default()
            .image_view(white_linear_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let default_material_ubo_info = vk::DescriptorBufferInfo::default()
            .buffer(self.default_material_ubo_buffer())
            .offset(0)
            .range(MaterialUniform::SIZE as u64);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&normal_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(2)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&mr_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(3)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&emissive_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(4)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(5)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(6)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(slice::from_ref(&default_material_ubo_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(7)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
        ];
        // SAFETY: set, imagen y sampler vivos; actualización síncrona.
        unsafe { self.ctx.device.update_descriptor_sets(&writes, &[]) };
        let handle = self
            .materials
            .insert(
                key,
                GpuMaterial {
                    set,
                    material_ubo: None,
                    color,
                    wrap_mode,
                    uv_tiling,
                    uv_offset,
                    uv_rotation,
                    alpha_mode,
                    alpha_cutoff,
                    texture,
                    normal_texture: self.normal_texture.clone(),
                    mr_texture: self.default_mr_texture.clone(),
                    emissive_texture: self.black_texture.clone(),
                    occlusion_strength: 1.0,
                    normal_scale: 1.0,
                    double_sided: false,
                    metallic_factor: 1.0,
                    roughness_factor: 1.0,
                    ao_texture: self.white_linear_texture.clone(),
                },
                self.frame_counter,
            )
            .cast::<Material>();
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube un material completo (albedo + normal + metallic_roughness + emissive)
    /// (D155) y devuelve su handle fuerte.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_material_pbr(
        &mut self,
        color: [f32; 4],
        albedo: Option<(&[u8], u32, u32)>,
        normal: Option<(&[u8], u32, u32)>,
        metallic_roughness: Option<(&[u8], u32, u32)>,
        emissive: Option<(&[u8], u32, u32)>,
        occlusion: Option<(&[u8], u32, u32)>,
        occlusion_strength: f32,
        metallic_factor: f32,
        roughness_factor: f32,
        wrap_mode: TextureWrapMode,
        uv_tiling: [f32; 2],
        uv_offset: [f32; 2],
        uv_rotation: f32,
        alpha_mode: AlphaMode,
        alpha_cutoff: f32,
        normal_scale: f32,
        double_sided: bool,
        emissive_factor: [f32; 3],
        emissive_strength: f32,
        // Modo spec/gloss (KHR_materials_pbrSpecularGlossiness): factor
        // especular (F0), intensidad de glossiness y su textura RGBA opcional.
        specular_factor: [f32; 3],
        glossiness_factor: f32,
        specular_glossiness_texture: Option<(&[u8], u32, u32)>,
        spec_gloss: bool,
    ) -> Result<MaterialHandle> {
        // Albedo es color: sRGB. Normal, MR, emisiva y oclusión son datos
        // (vectores/coeficientes), así que siempre van en UNORM lineal; si se
        // decodificaran como sRGB el shader recibiría valores sesgados.
        let albedo_handle = match albedo {
            Some((rgba, w, h)) => self.upload_texture(rgba, w, h)?,
            None => self.white_texture.clone(),
        };
        let normal_handle = match normal {
            Some((rgba, w, h)) => self.upload_texture_linear(rgba, w, h)?,
            None => self.normal_texture.clone(),
        };
        // Sin textura MR, el material PBR (glTF) usa factor solo: la textura
        // blanca 1x1 neutraliza rugosidad/metálico y evita que el fallback
        // dieléctrico [0,204,0,255] anule los factores (D8).
        let mr_handle = match metallic_roughness {
            Some((rgba, w, h)) => self.upload_texture_linear(rgba, w, h)?,
            None => self.white_linear_texture.clone(),
        };
        let emissive_handle = match emissive {
            Some((rgba, w, h)) => self.upload_texture_linear(rgba, w, h)?,
            None => self.black_texture.clone(),
        };
        // SpecularGlossiness es color (sRGB): RGB especular y A glossiness.
        // Sin textura, blanca 1x1 deja los factores escalares neutros.
        let specular_handle = match specular_glossiness_texture {
            Some((rgba, w, h)) => self.upload_texture(rgba, w, h)?,
            None => self.white_linear_texture.clone(),
        };
        let occlusion_handle = match occlusion {
            Some((rgba, w, h)) => self.upload_texture_linear(rgba, w, h)?,
            None => self.white_linear_texture.clone(),
        };
        let albedo_view = self.textures.get(&albedo_handle).expect("albedo").view;
        let normal_view = self.textures.get(&normal_handle).expect("normal").view;
        let mr_view = self.textures.get(&mr_handle).expect("mr").view;
        let emissive_view = self.textures.get(&emissive_handle).expect("emissive").view;
        let specular_view = self.textures.get(&specular_handle).expect("specular").view;
        let ao_view = self.textures.get(&occlusion_handle).expect("ao").view;
        let set_layouts = [self.pipeline.material_layout];
        let allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool)
            .set_layouts(&set_layouts);
        let set = unsafe { self.ctx.device.allocate_descriptor_sets(&allocate)?[0] };
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(albedo_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler = match wrap_mode {
            TextureWrapMode::Repeat => self.sampler,
            TextureWrapMode::Clamp => self.sampler_clamp,
        };
        let sampler_info = vk::DescriptorImageInfo::default().sampler(sampler);
        let normal_info = vk::DescriptorImageInfo::default()
            .image_view(normal_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let mr_info = vk::DescriptorImageInfo::default()
            .image_view(mr_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let emissive_info = vk::DescriptorImageInfo::default()
            .image_view(emissive_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ao_info = vk::DescriptorImageInfo::default()
            .image_view(ao_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let specular_info = vk::DescriptorImageInfo::default()
            .image_view(specular_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let material_params = MaterialUniform {
            base_color_factor: color,
            metallic_factor,
            roughness_factor,
            normal_scale,
            occlusion_strength,
            emissive_factor: [
                emissive_factor[0] * emissive_strength,
                emissive_factor[1] * emissive_strength,
                emissive_factor[2] * emissive_strength,
                1.0,
            ],
            specular_factor: [
                specular_factor[0],
                specular_factor[1],
                specular_factor[2],
                if spec_gloss { 1.0 } else { 0.0 },
            ],
            glossiness_factor,
            padding: [0.0; 3],
        };
        let mut material_ubo = self.allocator.create_buffer(
            MaterialUniform::SIZE as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        self.allocator
            .write_bytes(&mut material_ubo, bytemuck::bytes_of(&material_params))?;
        let material_ubo_info = vk::DescriptorBufferInfo::default()
            .buffer(material_ubo.buffer)
            .offset(0)
            .range(MaterialUniform::SIZE as u64);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&normal_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(2)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&mr_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(3)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&emissive_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(4)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(5)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(6)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(slice::from_ref(&material_ubo_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(7)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&specular_info)),
        ];
        unsafe { self.ctx.device.update_descriptor_sets(&writes, &[]) };
        let handle = self
            .materials
            .insert(
                MaterialKey {
                    texture: texture_key(
                        albedo.map(|(r, _, _)| r).unwrap_or(&[255, 255, 255, 255]),
                    ),
                    color: color.map(f32::to_bits),
                    wrap_mode,
                    alpha_mode,
                    alpha_cutoff_bits: alpha_cutoff.to_bits(),
                    metallic_factor_bits: metallic_factor.to_bits(),
                    roughness_factor_bits: roughness_factor.to_bits(),
                    normal_scale_bits: normal_scale.to_bits(),
                    double_sided,
                    emissive_texture: match emissive {
                        Some((rgba, _, _)) => linear_texture_key(rgba),
                        None => linear_texture_key(&[0, 0, 0, 255]),
                    },
                    emissive_factor_bits: emissive_factor.map(f32::to_bits),
                    emissive_strength_bits: emissive_strength.to_bits(),
                    spec_gloss,
                    specular_factor_bits: specular_factor.map(f32::to_bits),
                    glossiness_factor_bits: glossiness_factor.to_bits(),
                    specular_glossiness_texture: match specular_glossiness_texture {
                        Some((rgba, _, _)) => texture_key(rgba),
                        None => linear_texture_key(&[255, 255, 255, 255]),
                    },
                },
                GpuMaterial {
                    set,
                    material_ubo: Some(material_ubo),
                    color,
                    wrap_mode,
                    uv_tiling,
                    uv_offset,
                    uv_rotation,
                    alpha_mode,
                    alpha_cutoff,
                    texture: albedo_handle,
                    normal_texture: normal_handle,
                    mr_texture: mr_handle,
                    emissive_texture: emissive_handle,
                    occlusion_strength,
                    normal_scale,
                    double_sided,
                    metallic_factor,
                    roughness_factor,
                    ao_texture: occlusion_handle,
                },
                self.frame_counter,
            )
            .cast::<Material>();
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Sube un material cuya textura ya viene comprimida (BC1/BC3/BC7) y
    /// devuelve su handle fuerte.
    pub fn upload_material_compressed(
        &mut self,
        color: [f32; 4],
        data: &CompressedTextureData,
        wrap_mode: TextureWrapMode,
        uv_tiling: [f32; 2],
        uv_offset: [f32; 2],
        uv_rotation: f32,
    ) -> Result<MaterialHandle> {
        let texture_key_value = TextureKey {
            hash: gn_core::store::content_hash(
                &data
                    .mips
                    .first()
                    .map(|mip| mip.data.as_slice())
                    .unwrap_or(&[]),
            ),
            srgb: true,
        };
        let key = MaterialKey {
            texture: texture_key_value,
            color: color.map(f32::to_bits),
            wrap_mode,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff_bits: 0.5f32.to_bits(),
            metallic_factor_bits: 1.0f32.to_bits(),
            roughness_factor_bits: 1.0f32.to_bits(),
            normal_scale_bits: 1.0f32.to_bits(),
            double_sided: false,
            emissive_texture: linear_texture_key(&[0, 0, 0, 255]),
            emissive_factor_bits: [0u32; 3],
            emissive_strength_bits: 0,
            spec_gloss: false,
            specular_factor_bits: [0.04f32.to_bits(); 3],
            glossiness_factor_bits: 1.0f32.to_bits(),
            specular_glossiness_texture: linear_texture_key(&[255, 255, 255, 255]),
        };
        if let Some(handle) = self.materials.hit(&key) {
            if let Some(mat) = self.materials.get_mut(&handle) {
                mat.uv_tiling = uv_tiling;
                mat.uv_offset = uv_offset;
                mat.uv_rotation = uv_rotation;
            }
            self.log_resource_stats("carga", 0, 0, 0);
            return Ok(handle.cast::<Material>());
        }
        let texture = self.upload_texture_compressed(data)?;
        let view = self
            .textures
            .get(&texture)
            .expect("textura comprimida del material")
            .view;
        let set_layouts = [self.pipeline.material_layout];
        let allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool)
            .set_layouts(&set_layouts);
        let set = unsafe { self.ctx.device.allocate_descriptor_sets(&allocate)?[0] };
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler = match wrap_mode {
            TextureWrapMode::Repeat => self.sampler,
            TextureWrapMode::Clamp => self.sampler_clamp,
        };
        let sampler_info = vk::DescriptorImageInfo::default().sampler(sampler);
        let normal_view = self
            .textures
            .get(&self.normal_texture)
            .expect("normal fallback")
            .view;
        let default_mr_view = self
            .textures
            .get(&self.default_mr_texture)
            .expect("mr fallback")
            .view;
        let white_linear_view = self
            .textures
            .get(&self.white_linear_texture)
            .expect("white linear fallback")
            .view;
        let black_view = self
            .textures
            .get(&self.black_texture)
            .expect("black fallback")
            .view;
        let normal_info = vk::DescriptorImageInfo::default()
            .image_view(normal_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let mr_info = vk::DescriptorImageInfo::default()
            .image_view(default_mr_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let emissive_info = vk::DescriptorImageInfo::default()
            .image_view(black_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let ao_info = vk::DescriptorImageInfo::default()
            .image_view(white_linear_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let default_material_ubo_info = vk::DescriptorBufferInfo::default()
            .buffer(self.default_material_ubo_buffer())
            .offset(0)
            .range(MaterialUniform::SIZE as u64);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&normal_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(2)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&mr_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(3)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&emissive_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(4)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(5)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(6)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(slice::from_ref(&default_material_ubo_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(7)
                .dst_array_element(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&ao_info)),
        ];
        unsafe { self.ctx.device.update_descriptor_sets(&writes, &[]) };
        let handle = self
            .materials
            .insert(
                key,
                GpuMaterial {
                    set,
                    material_ubo: None,
                    color,
                    wrap_mode,
                    uv_tiling,
                    uv_offset,
                    uv_rotation,
                    alpha_mode: AlphaMode::Opaque,
                    alpha_cutoff: 0.5,
                    texture,
                    normal_texture: self.normal_texture.clone(),
                    mr_texture: self.default_mr_texture.clone(),
                    emissive_texture: self.black_texture.clone(),
                    occlusion_strength: 1.0,
                    normal_scale: 1.0,
                    double_sided: false,
                    metallic_factor: 1.0,
                    roughness_factor: 1.0,
                    ao_texture: self.white_linear_texture.clone(),
                },
                self.frame_counter,
            )
            .cast::<Material>();
        self.log_resource_stats("carga", 0, 0, 0);
        Ok(handle)
    }

    /// Handle del UBO por defecto del material. Siempre está inicializado
    /// después de `new_inner`; el `expect` cubre un error de programación,
    /// no un fallo de runtime.
    fn default_material_ubo_buffer(&self) -> vk::Buffer {
        self.default_material_ubo
            .as_ref()
            .expect("UBO por defecto del material no inicializado")
            .buffer
    }

    pub fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    pub fn invalidate(&mut self) {
        self.needs_recreate = true;
        self.old_retired = false;
    }

    /// Bundle del swapchain. Inválido solo en el renderer sin superficie
    /// (D80), cuyos caminos no deben llamarlo: `render` lo comprueba antes.
    fn bundle(&self) -> &Bundle {
        self.bundle
            .as_ref()
            .expect("renderer sin swapchain: usa render_offscreen")
    }

    /// Recrea swapchain, depth y (si cambia el formato) el pipeline.
    /// En un renderer sin swapchain (D80) no hace nada: el tamaño del
    /// destino offscreen lo fija cada llamada a `render_offscreen`.
    pub fn recreate(&mut self, width: u32, height: u32, force: bool) -> Result<()> {
        if width == 0 || height == 0 || self.bundle.is_none() {
            return Ok(());
        }
        if !should_recreate_swapchain(
            (self.extent.width, self.extent.height),
            (width, height),
            force,
        ) {
            return Ok(());
        }
        // SAFETY: capabilities con superficie válida; minimizada ⇒ extent 0.
        let capabilities = unsafe {
            self.ctx
                .surface_loader
                .get_physical_device_surface_capabilities(
                    self.ctx.physical_device,
                    self.ctx.surface,
                )?
        };
        if capabilities.max_image_extent.width == 0 || capabilities.max_image_extent.height == 0 {
            self.needs_recreate = true;
            return Ok(());
        }
        // SAFETY: sin trabajo en vuelo antes de destruir objetos antiguos.
        unsafe { self.ctx.device.device_wait_idle()? };

        let old_for_create = if self.old_retired {
            vk::SwapchainKHR::null()
        } else {
            self.bundle().handle
        };
        let old_to_destroy = self.bundle().handle;
        let new = create_bundle(
            &self.ctx,
            &self.swapchain_loader,
            width,
            height,
            old_for_create,
            self.no_vsync,
        )?;
        unsafe {
            for semaphore in &self.bundle().render_finished {
                self.ctx.device.destroy_semaphore(*semaphore, None);
            }
            for view in &self.bundle().views {
                self.ctx.device.destroy_image_view(*view, None);
            }
            self.swapchain_loader
                .destroy_swapchain(old_to_destroy, None);
        }

        // Depth: se recrea siempre con el nuevo extent.
        for depth in self.depths.drain(..) {
            destroy_depth(&self.ctx, &mut self.allocator, depth)?;
        }
        for _ in 0..FRAMES_IN_FLIGHT {
            self.depths.push(create_depth(
                &self.ctx,
                &mut self.allocator,
                self.depth_format,
                new.extent,
            )?);
        }

        if new.format != self.format {
            // El pipeline de escena es HDR fijo; solo se recrea el tonemap
            // (salida final sRGB) si cambia el formato del swapchain.
            self.tonemap_pipeline.destroy(&self.ctx);
            self.tonemap_pipeline = TonemapPipeline::new(&self.ctx, new.format)?;
        }
        self.format = new.format;
        self.extent = new.extent;
        self.bundle = Some(new);
        self.needs_recreate = false;
        self.old_retired = false;
        Ok(())
    }

    /// UBO de cámara y matriz de la luz del frame (D80: compartido por el
    /// camino de swapchain y por el offscreen del editor para que ambos
    /// dibujen exactamente igual). Devuelve también si las sombras están
    /// activas y la matriz de la luz calculada (sin aplicar ese filtro).
    fn frame_uniform(
        &self,
        view_matrix: Mat4,
        proj: Mat4,
        eye: Vec3,
        draw_items: &[DrawItem],
        valid_items: &[(bool, bool)],
        frame: usize,
    ) -> (CameraUniform, Vec<ShadowSlotPlan>, bool) {
        // Vista y proyección ya resueltas por el llamador (cámara libre del
        // editor o cámara de la escena). UBO por frame en vuelo.
        let view_proj = proj * view_matrix;

        // Caja de la escena dibujada y matriz de la luz (D75): la MISMA para el
        // pase de sombras y para el muestreo del shader principal.
        let mut scene_bounds: Option<Aabb> = None;
        for (item, (mesh_ok, _)) in draw_items.iter().zip(valid_items.iter()) {
            if !mesh_ok {
                continue;
            }
            if let Some(mesh) = self.meshes.get_by_key(&item.mesh) {
                let world_box = mesh.bounds.transformed(item.model);
                scene_bounds = Some(scene_bounds.map_or(world_box, |b| b.union(world_box)));
            }
        }
        // 4e revisión (D105): cada luz marcada con slot tiene su
        // propia matriz de luz (misma caja de escena, su dirección) y
        // sus propios parámetros de bias; sin slots no hay pases.
        // `shadow_flags` indica por sub-malla si proyecta sombra (1) o es
        // vidrio Blend omitido (0), para que cambiar el modo de alfa
        // invalide la caché del mapa.
        let mut shadow_flags: Vec<u8> = Vec::new();
        for (item, (mesh_ok, _)) in draw_items.iter().zip(valid_items.iter()) {
            if !mesh_ok {
                continue;
            }
            let Some(mesh) = self.meshes.get_by_key(&item.mesh) else {
                continue;
            };
            let use_mesh_materials = !mesh.materials.is_empty();
            if mesh.sub_meshes.is_empty() {
                let alpha_mode = self
                    .materials
                    .get_by_key(&item.material)
                    .map(|material| material.alpha_mode)
                    .unwrap_or(AlphaMode::Opaque);
                shadow_flags.push(u8::from(alpha_mode != AlphaMode::Blend));
            } else {
                for sub in &mesh.sub_meshes {
                    let mat_handle = if use_mesh_materials {
                        mesh.materials
                            .get(sub.material_index)
                            .cloned()
                            .unwrap_or(item.material.clone())
                    } else {
                        item.material.clone()
                    };
                    let alpha_mode = self
                        .materials
                        .get_by_key(&mat_handle)
                        .map(|material| material.alpha_mode)
                        .unwrap_or(AlphaMode::Opaque);
                    shadow_flags.push(u8::from(alpha_mode != AlphaMode::Blend));
                }
            }
        }
        let (slots, _) = shadow_slots(&self.lights);
        let mut shadow_plans: Vec<ShadowSlotPlan> = Vec::new();
        let mut light_view_projs = [Mat4::IDENTITY.to_cols_array(); MAX_SHADOW_LIGHTS];
        let mut shadow_params = [[0.0f32; 4]; MAX_SHADOW_LIGHTS];
        let mut texel_world_slot0 = 0.0f32;
        if let Some(bounds) = scene_bounds {
            for (index, light) in self.lights.iter().enumerate() {
                let slot = slots[index];
                if slot < 0 {
                    continue;
                }
                let dir = Vec3::from_array(light.direction);
                let dir = if dir.length_squared() > 1e-12 {
                    dir.normalize()
                } else {
                    Vec3::NEG_Y
                };
                // Direccionales: proyección ortográfica infinita. Punto: caja
                // desde la posición de la luz (omnidireccional). Foco: cono en
                // perspectiva real. Área: perspectiva según su normal y tamaño.
                let matrix = match light.kind {
                    LightKind::Point => gn_math::light_view_proj_at(
                        Vec3::from_array(light.position),
                        (bounds.min, bounds.max),
                    ),
                    LightKind::Spot => light_view_proj_spot(
                        Vec3::from_array(light.position),
                        dir,
                        light.outer_angle,
                        light.range,
                    ),
                    LightKind::Area => light_view_proj_area(
                        Vec3::from_array(light.position),
                        dir,
                        light.size,
                        light.range,
                    ),
                    LightKind::Directional => {
                        gn_math::light_view_proj(dir, (bounds.min, bounds.max))
                    }
                };
                let slot = slot as usize;
                light_view_projs[slot] = matrix.to_cols_array();
                let texel_world = texel_world_size(matrix);
                if slot == 0 {
                    texel_world_slot0 = texel_world;
                }
                // Las proyecciones en perspectiva (foco y área) codifican la
                // escala `far/(far-near)` como valor negativo: el shader usa
                // `(scale - z_ndc) / w` para pasar el bias de mundo a clip a la
                // distancia real del receptor, sin comerse la sombra en el suelo.
                let clip_param = match light.kind {
                    LightKind::Spot | LightKind::Area => -perspective_clip_scale(light.range),
                    LightKind::Point => clip_per_world_depth(matrix),
                    LightKind::Directional => clip_per_world(matrix, dir),
                };
                shadow_params[slot] =
                    [clip_param, SHADOW_BIAS_BASE, SHADOW_BIAS_SLOPE, texel_world];
                // Caché (4c.6 parcial): este slot/frame solo regraba
                // si la huella (dirección + escena) cambió desde que
                // se grabó su imagen actual.
                let fingerprint = shadow_fingerprint(
                    draw_items,
                    valid_items,
                    Some(&bounds),
                    matrix,
                    &shadow_flags,
                );
                let needs_record = self.shadow_cache[slot][frame] != Some(fingerprint);
                shadow_plans.push(ShadowSlotPlan {
                    slot,
                    matrix,
                    fingerprint,
                    needs_record,
                });
            }
        }
        let shadows_on = self.shadows_enabled && !shadow_plans.is_empty();
        if !shadows_on {
            // Sin pases: el shader no muestrea (params a cero por slot).
            shadow_params = [[0.0f32; 4]; MAX_SHADOW_LIGHTS];
        }
        let shadow_count = shadow_plans.len() as f32;

        // Arrays del UBO: dirección y slot (en w) en `lights_dir`,
        // color e intensidad (en w) en `lights_color`, posición y tipo
        // (en w) en `lights_pos`, y parámetros en `lights_params`
        // (rango, cosenos del cono y lado del área).
        let mut lights_dir = [[0.0f32; 4]; MAX_LIGHTS];
        let mut lights_color = [[0.0f32; 4]; MAX_LIGHTS];
        let mut lights_pos = [[0.0f32; 4]; MAX_LIGHTS];
        let mut lights_params = [[0.0f32; 4]; MAX_LIGHTS];
        for (index, light) in self.lights.iter().enumerate() {
            lights_dir[index] = [
                light.direction[0],
                light.direction[1],
                light.direction[2],
                slots[index] as f32,
            ];
            lights_color[index] = [
                light.color[0],
                light.color[1],
                light.color[2],
                light.intensity,
            ];
            lights_pos[index] = [
                light.position[0],
                light.position[1],
                light.position[2],
                light.kind.shader_code(),
            ];
            lights_params[index] = [
                light.range,
                light.inner_angle.to_radians().cos(),
                light.outer_angle.to_radians().cos(),
                light.size,
            ];
        }

        let uniform = CameraUniform {
            view: view_matrix.to_cols_array(),
            proj: proj.to_cols_array(),
            view_proj: view_proj.to_cols_array(),
            camera_pos: [eye.x, eye.y, eye.z, 1.0],
            lights_dir,
            lights_color,
            lights_pos,
            lights_params,
            ambient_intensity: [
                self.ambient,
                self.lights.len() as f32,
                if self.lights.is_empty() { 0.0 } else { 1.0 },
                shadow_count,
            ],
            // Cielo azul suave (lineal); w reservado.
            ambient_sky: [0.86, 0.92, 1.0, 0.0],
            // Suelo cálido (lineal); w reservado.
            ambient_ground: [0.32, 0.30, 0.27, 0.0],
            light_view_projs,
            // Por slot: x=clip por mundo (0 apaga el muestreo de ese
            // slot), y=bias base, z=bias de pendiente, w=texel en mundo.
            shadow_params,
            // x=radio PCF, y=texel en uv, z=texel en mundo del slot 0, w=spread (D77).
            shadow_pcf: [
                self.shadow_pcf_radius as f32,
                1.0 / SHADOW_MAP_SIZE as f32,
                texel_world_slot0,
                self.shadow_spread,
            ],
            exposure: [self.exposure, 0.0, 0.0, 0.0],
        };
        (uniform, shadow_plans, shadows_on)
    }

    /// Dibuja un frame. `angle` en radianes (determinista en captura).
    pub fn render(
        &mut self,
        width: u32,
        height: u32,
        capture: bool,
        camera: &Camera,
        draw_items: &[DrawItem],
        dump_shadowmap: bool,
    ) -> Result<RenderOutput> {
        if width == 0 || height == 0 {
            return Ok(RenderOutput::default());
        }
        if self.bundle.is_none() {
            return Err(RhiError::MissingRequirement(
                "render (swapchain) llamado en un Renderer sin swapchain; usa render_offscreen"
                    .into(),
            ));
        }
        if self.needs_recreate {
            self.recreate(width, height, true)?;
            return Ok(RenderOutput::default());
        }

        // Destrucción diferida: un frame lógico monotóno por render (D54).
        self.frame_counter += 1;
        let frame_actual = self.frame_counter;
        self.collect_resources(frame_actual)?;
        // Handles inválidos: aviso único y se omiten en el dibujo.
        let valid_items = self.resolve_items(draw_items);

        let frame = self.frame_index;
        self.prepare_ui(frame, self.extent.width, self.extent.height)?;
        self.prepare_ui3d(frame)?;

        let aspect = self.extent.width as f32 / self.extent.height as f32;
        // Convención ÚNICA (D47): proyección Y-up RH (directx) + viewport
        // positivo + front_face CCW.
        let view = camera.view();
        let proj = camera_proj(aspect, self.near);
        let view_proj = proj * view;
        let (uniform, shadow_plans, shadows_on) =
            self.frame_uniform(view, proj, camera.position, draw_items, &valid_items, frame);
        self.ensure_shadow_maps(shadow_plans.len())?;
        // Solo regraban los slots cuya huella cambió en este frame.
        let mut shadow_lights: Vec<(usize, Mat4)> = if shadows_on {
            shadow_plans
                .iter()
                .filter(|plan| plan.needs_record)
                .map(|plan| (plan.slot, plan.matrix))
                .collect()
        } else {
            Vec::new()
        };
        // El volcado lee el mapa del slot 0 copiándolo en su pase: si
        // la caché lo iba a saltar, se regraba este frame.
        if dump_shadowmap
            && shadows_on
            && !shadow_lights.iter().any(|(slot, _)| *slot == 0)
            && let Some(plan) = shadow_plans.iter().find(|plan| plan.slot == 0)
        {
            shadow_lights.push((plan.slot, plan.matrix));
        }
        self.allocator.write_bytes(
            &mut self.uniform_buffers[frame],
            bytemuck::bytes_of(&uniform),
        )?;
        self.write_ui3d_view_proj(&uniform.view_proj)?;
        self.ensure_scene_hdr_target(frame, self.extent.width, self.extent.height)?;

        let device = &self.ctx.device;
        let row_pitch = align_up(self.extent.width * 4, 256);
        let readback = if capture {
            Some(
                self.allocator
                    .create_readback_buffer((row_pitch * self.extent.height) as u64)?,
            )
        } else {
            None
        };
        // Buffer del volcado del mapa de sombras (f32 por texel). Sin pase de
        // sombras no hay nada que copiar: no se crea para no leer basura.
        let shadow_readback = if dump_shadowmap && shadows_on {
            match self
                .allocator
                .create_readback_buffer((SHADOW_MAP_SIZE * SHADOW_MAP_SIZE * 4) as u64)
            {
                Ok(buffer) => Some(buffer),
                Err(err) => {
                    if let Some(buffer) = readback {
                        let _ = self.allocator.destroy_buffer(buffer);
                    }
                    return Err(err);
                }
            }
        } else {
            None
        };

        // SAFETY: fence propio del frame, ya esperado en el ciclo anterior.
        unsafe { device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)? };

        let acquire_start = std::time::Instant::now();
        let (image_index, suboptimal) = match unsafe {
            self.swapchain_loader.acquire_next_image(
                self.bundle().handle,
                u64::MAX,
                self.acquire_semaphores[frame],
                vk::Fence::null(),
            )
        } {
            Ok(result) => result,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                if let Some(buffer) = readback {
                    self.allocator.destroy_buffer(buffer)?;
                }
                if let Some(buffer) = shadow_readback {
                    self.allocator.destroy_buffer(buffer)?;
                }
                self.needs_recreate = true;
                self.old_retired = true;
                return Ok(RenderOutput::default());
            }
            Err(err) => return Err(err.into()),
        };
        self.last_acquire_ms = acquire_start.elapsed().as_secs_f32() * 1000.0;
        if suboptimal {
            self.needs_recreate = true;
            self.old_retired = true;
        }

        // Actualizar el set de tonemap tras esperar el fence del frame.
        let tonemap_view = self.scene_hdr_targets[frame]
            .as_ref()
            .expect("scene hdr")
            .view;
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(tonemap_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler_info = vk::DescriptorImageInfo::default().sampler(self.tonemap_sampler);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.tonemap_sets[frame])
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(self.tonemap_sets[frame])
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };

        unsafe {
            device.reset_fences(slice::from_ref(&self.fences[frame]))?;
            device.reset_command_buffer(
                self.command_buffers[frame],
                vk::CommandBufferResetFlags::RELEASE_RESOURCES,
            )?;
            let scene_hdr = self.scene_hdr_targets[frame].as_ref().expect("scene hdr");
            let scene_image = scene_hdr.image;
            let scene_view = scene_hdr.view;
            let final_image = self.bundle().images[image_index as usize];
            let final_view = self.bundle().views[image_index as usize];
            self.record(
                frame,
                scene_image,
                scene_view,
                final_image,
                final_view,
                vk::ImageLayout::UNDEFINED,
                &self.depths[frame],
                self.extent,
                vk::ImageLayout::PRESENT_SRC_KHR,
                readback.as_ref(),
                shadow_readback.as_ref(),
                &shadow_lights,
                row_pitch,
                view_proj,
                camera.position,
                true,
                draw_items,
                &valid_items,
            )?;
        }
        // La grabación salió bien: la huella queda guardada por slot
        // y frame, y los siguientes frames reutilizan el mapa.
        for (slot, _) in &shadow_lights {
            if let Some(plan) = shadow_plans.iter().find(|plan| plan.slot == *slot) {
                self.shadow_cache[plan.slot][frame] = Some(plan.fingerprint);
            }
        }

        let wait_stages = [vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(slice::from_ref(&self.acquire_semaphores[frame]))
            .wait_dst_stage_mask(&wait_stages)
            .command_buffers(slice::from_ref(&self.command_buffers[frame]))
            .signal_semaphores(slice::from_ref(
                &self.bundle().render_finished[image_index as usize],
            ));

        // SAFETY: semáforos y command buffer válidos; fence reseteado.
        unsafe {
            device.queue_submit(self.ctx.queue, slice::from_ref(&submit), self.fences[frame])?;
        }

        // La captura de color y el volcado del mapa de sombras necesitan el
        // fence antes de leer las memorias mapeadas.
        if readback.is_some() || shadow_readback.is_some() {
            // SAFETY: fence propio del submit actual.
            unsafe {
                device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            }
        }
        let captured = if let Some(buffer) = readback {
            let pixels = self.allocator.read_bytes(&buffer)?;
            let image = Self::convert_capture(pixels, row_pitch, self.extent, self.format, false);
            self.allocator.destroy_buffer(buffer)?;
            Some(image)
        } else {
            None
        };
        let shadow_dump = if let Some(buffer) = shadow_readback {
            let bytes = self.allocator.read_bytes(&buffer)?;
            let depths = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| f32::from_le_bytes(*chunk))
                .collect();
            self.allocator.destroy_buffer(buffer)?;
            Some(ShadowDump {
                size: SHADOW_MAP_SIZE,
                depths,
            })
        } else {
            None
        };

        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(slice::from_ref(
                &self.bundle().render_finished[image_index as usize],
            ))
            .swapchains(slice::from_ref(&self.bundle().handle))
            .image_indices(slice::from_ref(&image_index));
        match unsafe {
            self.swapchain_loader
                .queue_present(self.ctx.queue, &present)
        } {
            Ok(true) => {
                self.needs_recreate = true;
                self.old_retired = true;
            }
            Ok(false) => {}
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::SUBOPTIMAL_KHR) => {
                self.needs_recreate = true;
                self.old_retired = true;
            }
            Err(err) => return Err(err.into()),
        }

        self.frame_index = (frame + 1) % FRAMES_IN_FLIGHT;
        Ok(RenderOutput {
            captured,
            shadow_dump,
        })
    }

    /// Dibuja la escena a una imagen offscreen del tamaño pedido y la lee de
    /// vuelta a CPU (D80: Viewport del editor). Mismas pasadas y pipelines que
    /// `render`; sin acquire/present, y el fence se espera siempre porque el
    /// resultado se lee en CPU antes de volver. El destino se recrea solo si
    /// cambia el tamaño.
    pub fn render_offscreen(
        &mut self,
        width: u32,
        height: u32,
        camera: &Camera,
        draw_items: &[DrawItem],
    ) -> Result<CapturedImage> {
        self.render_offscreen_inner(width, height, camera, draw_items, None)
    }

    /// Como `render_offscreen`, pero componiendo en GPU el contorno de la
    /// entidad seleccionada (D87): la escena y la máscara de picking se
    /// muestrean en un pass a pantalla completa que pinta el anillo
    /// dilatando la silueta visible. Solo en el renderer sin swapchain
    /// (su formato no cambia); con swapchain es un error claro.
    pub fn render_offscreen_with_outline(
        &mut self,
        width: u32,
        height: u32,
        camera: &Camera,
        draw_items: &[DrawItem],
        outline: Option<OutlineSpec<'_>>,
    ) -> Result<CapturedImage> {
        self.render_offscreen_with_outline_aspect(
            width,
            height,
            width as f32 / height.max(1) as f32,
            camera,
            draw_items,
            outline,
        )
    }

    pub fn render_offscreen_with_outline_aspect(
        &mut self,
        width: u32,
        height: u32,
        aspect: f32,
        camera: &Camera,
        draw_items: &[DrawItem],
        outline: Option<OutlineSpec<'_>>,
    ) -> Result<CapturedImage> {
        if outline.is_some() && self.bundle.is_some() {
            return Err(RhiError::MissingRequirement(
                "el contorno solo está disponible en el renderer sin swapchain (editor)".into(),
            ));
        }
        let outline =
            outline.filter(|spec| spec.items.iter().any(|item| item.id == spec.selected_id));
        self.render_offscreen_inner_aspect(width, height, aspect, camera, draw_items, outline)
    }

    fn render_offscreen_inner(
        &mut self,
        width: u32,
        height: u32,
        camera: &Camera,
        draw_items: &[DrawItem],
        outline: Option<OutlineSpec<'_>>,
    ) -> Result<CapturedImage> {
        self.render_offscreen_inner_aspect(
            width,
            height,
            width as f32 / height.max(1) as f32,
            camera,
            draw_items,
            outline,
        )
    }

    fn render_offscreen_inner_aspect(
        &mut self,
        width: u32,
        height: u32,
        aspect: f32,
        camera: &Camera,
        draw_items: &[DrawItem],
        outline: Option<OutlineSpec<'_>>,
    ) -> Result<CapturedImage> {
        let view = camera.view();
        let proj = camera_proj(aspect.max(1e-4), self.near);
        self.render_offscreen_matrices(
            width,
            height,
            view,
            proj,
            camera.position,
            draw_items,
            outline,
            true,
        )
    }

    /// Renderiza la escena con matrices explícitas de vista y proyección y
    /// sin los elementos del editor (rejilla ni ejes): vista previa de la
    /// cámara del juego. Sombras y luces siguen el camino normal.
    pub fn render_offscreen_from_matrices(
        &mut self,
        width: u32,
        height: u32,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        draw_items: &[DrawItem],
    ) -> Result<CapturedImage> {
        self.render_offscreen_matrices(width, height, view, proj, eye, draw_items, None, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_offscreen_matrices(
        &mut self,
        width: u32,
        height: u32,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        draw_items: &[DrawItem],
        outline: Option<OutlineSpec<'_>>,
        show_helpers: bool,
    ) -> Result<CapturedImage> {
        if width == 0 || height == 0 {
            return Err(RhiError::MissingRequirement(format!(
                "render_offscreen con tamaño {width}x{height}: el viewport necesita un tamaño mayor que cero"
            )));
        }
        self.ensure_offscreen_target(width, height)?;
        if outline.is_some() {
            self.ensure_picking_target(width, height)?;
            self.ensure_composite_target(width, height)?;
        }

        // Destrucción diferida: un frame lógico monotóno por render (D54).
        self.frame_counter += 1;
        let frame_actual = self.frame_counter;
        self.collect_resources(frame_actual)?;
        let valid_items = self.resolve_items(draw_items);
        let frame = self.frame_index;
        self.prepare_ui(frame, width, height)?;
        self.prepare_ui3d(frame)?;

        let (uniform, shadow_plans, shadows_on) =
            self.frame_uniform(view, proj, eye, draw_items, &valid_items, frame);
        self.ensure_shadow_maps(shadow_plans.len())?;
        // Solo regraban los slots cuya huella cambió en este frame.
        let shadow_lights: Vec<(usize, Mat4)> = if shadows_on {
            shadow_plans
                .iter()
                .filter(|plan| plan.needs_record)
                .map(|plan| (plan.slot, plan.matrix))
                .collect()
        } else {
            Vec::new()
        };
        self.allocator.write_bytes(
            &mut self.uniform_buffers[frame],
            bytemuck::bytes_of(&uniform),
        )?;
        self.write_ui3d_view_proj(&uniform.view_proj)?;
        self.ensure_scene_hdr_target(frame, width, height)?;

        let device = &self.ctx.device;
        let row_pitch = align_up(width * 4, 256);
        let readback = self
            .allocator
            .create_readback_buffer((row_pitch * height) as u64)?;
        let target_extent = vk::Extent2D { width, height };

        // SAFETY: fence propio del frame, ya esperado en el ciclo anterior;
        // destino offscreen vivo del tamaño asegurado.
        let tonemap_view = self.scene_hdr_targets[frame]
            .as_ref()
            .expect("scene hdr")
            .view;
        let image_info = vk::DescriptorImageInfo::default()
            .image_view(tonemap_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let sampler_info = vk::DescriptorImageInfo::default().sampler(self.tonemap_sampler);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.tonemap_sets[frame])
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(self.tonemap_sets[frame])
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
        ];
        unsafe {
            device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            device.update_descriptor_sets(&writes, &[]);
            device.reset_fences(slice::from_ref(&self.fences[frame]))?;
            device.reset_command_buffer(
                self.command_buffers[frame],
                vk::CommandBufferResetFlags::RELEASE_RESOURCES,
            )?;
            let target = self
                .offscreen
                .as_ref()
                .expect("destino offscreen asegurado arriba");
            let scene_hdr = self.scene_hdr_targets[frame].as_ref().expect("scene hdr");
            let scene_image = scene_hdr.image;
            let scene_view = scene_hdr.view;
            self.record(
                frame,
                scene_image,
                scene_view,
                target.image,
                target.view,
                vk::ImageLayout::UNDEFINED,
                &self.offscreen_depths[frame],
                target_extent,
                if outline.is_some() {
                    // La escena se muestrea en el pass de composición.
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                } else {
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
                },
                if outline.is_some() {
                    None
                } else {
                    Some(&readback)
                },
                None,
                &shadow_lights,
                row_pitch,
                proj * view,
                eye,
                show_helpers,
                draw_items,
                &valid_items,
            )?;
        }
        for (slot, _) in &shadow_lights {
            if let Some(plan) = shadow_plans.iter().find(|plan| plan.slot == *slot) {
                self.shadow_cache[plan.slot][frame] = Some(plan.fingerprint);
            }
        }

        let submit = vk::SubmitInfo::default()
            .command_buffers(slice::from_ref(&self.command_buffers[frame]));
        // SAFETY: sin semáforos (no hay swapchain); fence reseteado.
        unsafe {
            device.queue_submit(self.ctx.queue, slice::from_ref(&submit), self.fences[frame])?;
        }
        // SAFETY: el resultado se lee en CPU; fence propio del submit actual.
        unsafe {
            device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
        }

        if let Some(spec) = outline {
            self.update_composite_descriptors(frame);

            // Silueta perpetua (D94): solo la entidad seleccionada, sin
            // test de profundidad, hacia SHADER_READ_ONLY (sin readback).
            // SAFETY: fence ya esperado y reseteado en el submit anterior
            // (vuelve a estar en estado señalado tras la espera).
            unsafe {
                device.reset_fences(slice::from_ref(&self.fences[frame]))?;
                device.reset_command_buffer(
                    self.command_buffers[frame],
                    vk::CommandBufferResetFlags::RELEASE_RESOURCES,
                )?;
                let target = self
                    .picking_target
                    .as_ref()
                    .expect("destino de picking asegurado arriba");
                let selected_item = spec
                    .items
                    .iter()
                    .find(|item| item.id == spec.selected_id)
                    .expect("el wrapper garantiza el ítem seleccionado");
                self.record_silhouette(
                    frame,
                    target.image,
                    target.view,
                    target_extent,
                    selected_item,
                )?;
            }
            let submit = vk::SubmitInfo::default()
                .command_buffers(slice::from_ref(&self.command_buffers[frame]));
            // SAFETY: fence reseteado; sin semáforos.
            unsafe {
                device.queue_submit(
                    self.ctx.queue,
                    slice::from_ref(&submit),
                    self.fences[frame],
                )?;
                device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            }

            // Pass de composición hacia el destino de salida, con readback.
            let push = CompositePush {
                thickness: spec.thickness_px as f32,
                _padding: [0.0; 3],
                id: [
                    spec.selected_id[0] as f32 / 255.0,
                    spec.selected_id[1] as f32 / 255.0,
                    spec.selected_id[2] as f32 / 255.0,
                    1.0,
                ],
            };
            // SAFETY: fence en estado señalado tras la espera anterior.
            unsafe {
                device.reset_fences(slice::from_ref(&self.fences[frame]))?;
                device.reset_command_buffer(
                    self.command_buffers[frame],
                    vk::CommandBufferResetFlags::RELEASE_RESOURCES,
                )?;
                let target = self
                    .composite_target
                    .as_ref()
                    .expect("destino de composición asegurado arriba");
                self.record_composite(
                    frame,
                    target.image,
                    target.view,
                    target_extent,
                    &push,
                    &readback,
                    row_pitch,
                )?;
            }
            let submit = vk::SubmitInfo::default()
                .command_buffers(slice::from_ref(&self.command_buffers[frame]));
            // SAFETY: fence reseteado; sin semáforos.
            unsafe {
                device.queue_submit(
                    self.ctx.queue,
                    slice::from_ref(&submit),
                    self.fences[frame],
                )?;
                device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            }
        }

        let pixels = self.allocator.read_bytes(&readback);
        let destroy_result = self.allocator.destroy_buffer(readback);
        let pixels = pixels?;
        destroy_result?;
        self.frame_index = (frame + 1) % FRAMES_IN_FLIGHT;
        Ok(Self::convert_capture(
            pixels,
            row_pitch,
            target_extent,
            self.format,
            outline.is_none(),
        ))
    }

    /// Crea el destino offscreen (color + depth por frame) si falta o cambió
    /// el tamaño; si no, no toca nada. Destruye el anterior tras `wait_idle`.
    fn ensure_offscreen_target(&mut self, width: u32, height: u32) -> Result<()> {
        let extent = vk::Extent2D { width, height };
        if self
            .offscreen
            .as_ref()
            .is_some_and(|target| target.extent == extent)
            && self.offscreen_depths.len() == FRAMES_IN_FLIGHT
        {
            self.extent = extent;
            return Ok(());
        }
        // SAFETY: sin trabajo en vuelo antes de destruir el destino viejo.
        unsafe { self.ctx.device.device_wait_idle()? };
        self.destroy_offscreen_target()?;

        self.offscreen = Some(self.make_color_target(self.format, extent)?);
        for _ in 0..FRAMES_IN_FLIGHT {
            let depth = create_depth(&self.ctx, &mut self.allocator, self.depth_format, extent)?;
            self.offscreen_depths.push(depth);
        }
        self.extent = extent;
        Ok(())
    }

    /// Destruye el destino offscreen y sus depths. Exige `wait_idle` previo
    /// (o un renderer recién creado, sin trabajo en vuelo).
    fn destroy_offscreen_target(&mut self) -> Result<()> {
        if let Some(target) = self.offscreen.take() {
            // SAFETY: sin trabajo en vuelo (wait_idle del llamador).
            unsafe {
                self.ctx.device.destroy_image_view(target.view, None);
                self.ctx.device.destroy_image(target.image, None);
            }
            self.allocator.free_image(target.allocation)?;
        }
        for depth in self.offscreen_depths.drain(..) {
            destroy_depth(&self.ctx, &mut self.allocator, depth)?;
        }
        Ok(())
    }

    /// Crea una imagen de color (`COLOR_ATTACHMENT | TRANSFER_SRC`) con su
    /// memoria y vista, para el viewport o para el picking (D84, UNORM).
    fn make_color_target(
        &mut self,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<OffscreenTarget> {
        // SAFETY: consulta de propiedades de formato con dispositivo válido.
        let features = unsafe {
            self.ctx
                .instance
                .get_physical_device_format_properties(self.ctx.physical_device, format)
                .optimal_tiling_features
        };
        let needed_features = vk::FormatFeatureFlags::COLOR_ATTACHMENT
            | vk::FormatFeatureFlags::TRANSFER_SRC
            | vk::FormatFeatureFlags::SAMPLED_IMAGE;
        // SAMPLED además: la escena y la máscara se muestrean en el pass de
        // composición del contorno (D87); sin ese uso, la validación
        // rechaza los layouts SHADER_READ_ONLY y los descriptores.
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::SAMPLED;
        if !features.contains(needed_features) {
            return Err(RhiError::MissingRequirement(format!(
                "el formato {format:?} no soporta {needed_features:?} (tiene {features:?}) para un destino offscreen"
            )));
        }

        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent.into())
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: estructura válida y dispositivo activo.
        let image = unsafe { self.ctx.device.create_image(&info, None)? };
        let requirements = unsafe { self.ctx.device.get_image_memory_requirements(image) };
        let allocation = match self.allocator.allocate_image(requirements) {
            Ok(allocation) => allocation,
            Err(err) => {
                // SAFETY: imagen recién creada y sin uso.
                unsafe { self.ctx.device.destroy_image(image, None) };
                return Err(err);
            }
        };
        // SAFETY: memoria y offset son los que gpu-allocator reservó para `image`.
        if let Err(err) = unsafe {
            self.ctx
                .device
                .bind_image_memory(image, allocation.memory(), allocation.offset())
        } {
            // SAFETY: imagen sin uso; se libera la memoria reservada.
            unsafe { self.ctx.device.destroy_image(image, None) };
            let _ = self.allocator.free_image(allocation);
            return Err(err.into());
        }
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(1),
            );
        // SAFETY: imagen y formato válidos; la view se guarda hasta destruirla.
        let view = match unsafe { self.ctx.device.create_image_view(&view_info, None) } {
            Ok(view) => view,
            Err(err) => {
                // SAFETY: imagen sin uso; se libera la memoria reservada.
                unsafe { self.ctx.device.destroy_image(image, None) };
                let _ = self.allocator.free_image(allocation);
                return Err(err.into());
            }
        };
        Ok(OffscreenTarget {
            image,
            view,
            allocation,
            extent,
            format,
        })
    }

    /// Destino de picking (D84): igual que el offscreen pero UNORM; se
    /// recrea solo al cambiar el tamaño.
    fn ensure_picking_target(&mut self, width: u32, height: u32) -> Result<()> {
        let extent = vk::Extent2D { width, height };
        if self
            .picking_target
            .as_ref()
            .is_some_and(|target| target.extent == extent)
            && self.picking_depths.len() == FRAMES_IN_FLIGHT
        {
            return Ok(());
        }
        // SAFETY: sin trabajo en vuelo antes de destruir el destino viejo.
        unsafe { self.ctx.device.device_wait_idle()? };
        self.destroy_picking_target()?;
        self.picking_target = Some(self.make_color_target(PICKING_FORMAT, extent)?);
        for _ in 0..FRAMES_IN_FLIGHT {
            let depth = create_depth(&self.ctx, &mut self.allocator, self.depth_format, extent)?;
            self.picking_depths.push(depth);
        }
        Ok(())
    }

    /// Destruye el destino de picking y sus depths. Exige `wait_idle` previo.
    fn destroy_picking_target(&mut self) -> Result<()> {
        if let Some(target) = self.picking_target.take() {
            // SAFETY: sin trabajo en vuelo (wait_idle del llamador).
            unsafe {
                self.ctx.device.destroy_image_view(target.view, None);
                self.ctx.device.destroy_image(target.image, None);
            }
            self.allocator.free_image(target.allocation)?;
        }
        for depth in self.picking_depths.drain(..) {
            destroy_depth(&self.ctx, &mut self.allocator, depth)?;
        }
        Ok(())
    }

    /// Dibuja los ítems de picking con su color plano sobre el destino
    /// UNORM y lee la imagen de vuelta (D84). Solo se llama al hacer click
    /// en el Viewport: nunca por frame. Fondo negro = sin entidad.
    pub fn render_picking(
        &mut self,
        width: u32,
        height: u32,
        camera: &Camera,
        items: &[PickItem],
    ) -> Result<CapturedImage> {
        if width == 0 || height == 0 {
            return Err(RhiError::MissingRequirement(format!(
                "render_picking con tamaño {width}x{height}: el viewport necesita un tamaño mayor que cero"
            )));
        }
        self.ensure_picking_target(width, height)?;

        self.frame_counter += 1;
        let frame_actual = self.frame_counter;
        self.collect_resources(frame_actual)?;
        let draw_items: Vec<DrawItem> = items.iter().map(|pick| pick.item.clone()).collect();
        let valid_items = self.resolve_items(&draw_items);
        let frame = self.frame_index;

        let aspect = width as f32 / height as f32;
        let view = camera.view();
        let proj = camera_proj(aspect, self.near);
        let (uniform, _, _) = self.frame_uniform(
            view,
            proj,
            camera.position,
            &draw_items,
            &valid_items,
            frame,
        );
        self.allocator.write_bytes(
            &mut self.uniform_buffers[frame],
            bytemuck::bytes_of(&uniform),
        )?;

        let device = &self.ctx.device;
        let row_pitch = align_up(width * 4, 256);
        let readback = self
            .allocator
            .create_readback_buffer((row_pitch * height) as u64)?;
        let target_extent = vk::Extent2D { width, height };

        // SAFETY: fence propio del frame, ya esperado en el ciclo anterior;
        // destino de picking vivo del tamaño asegurado.
        unsafe {
            device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            device.reset_fences(slice::from_ref(&self.fences[frame]))?;
            device.reset_command_buffer(
                self.command_buffers[frame],
                vk::CommandBufferResetFlags::RELEASE_RESOURCES,
            )?;
            let target = self
                .picking_target
                .as_ref()
                .expect("destino de picking asegurado arriba");
            self.record_picking(
                frame,
                target.image,
                target.view,
                &self.picking_depths[frame],
                target_extent,
                Some(&readback),
                row_pitch,
                items,
                &valid_items,
            )?;
        }

        let submit = vk::SubmitInfo::default()
            .command_buffers(slice::from_ref(&self.command_buffers[frame]));
        // SAFETY: sin semáforos; fence reseteado.
        unsafe {
            device.queue_submit(self.ctx.queue, slice::from_ref(&submit), self.fences[frame])?;
        }
        // SAFETY: el resultado se lee en CPU; fence propio del submit actual.
        unsafe {
            device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
        }
        let pixels = self.allocator.read_bytes(&readback);
        let destroy_result = self.allocator.destroy_buffer(readback);
        let pixels = pixels?;
        destroy_result?;
        self.frame_index = (frame + 1) % FRAMES_IN_FLIGHT;
        // Sin forzar alfa (D87): a la máscara solo le importan los RGB del
        // código, y forzar el alfa costeaba un bucle por píxel por frame.
        Ok(Self::convert_capture(
            pixels,
            row_pitch,
            target_extent,
            PICKING_FORMAT,
            false,
        ))
    }

    /// Graba el pase de picking: fondo negro, cada ítem con su color plano.
    /// Con `readback` copia a CPU y vuelve a `COLOR_ATTACHMENT_OPTIMAL`;
    /// sin él deja la imagen en `SHADER_READ_ONLY_OPTIMAL` para el pass de
    /// composición (D87).
    #[allow(clippy::too_many_arguments)] // destino + frame, igual que `record`
    unsafe fn record_picking(
        &self,
        frame: usize,
        image: vk::Image,
        view: vk::ImageView,
        depth: &DepthImage,
        extent: vk::Extent2D,
        readback: Option<&GpuBuffer>,
        row_pitch: u32,
        items: &[PickItem],
        valid_items: &[(bool, bool)],
    ) -> Result<()> {
        let device = &self.ctx.device;
        let command_buffer = self.command_buffers[frame];
        let color_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);
        let depth_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::DEPTH)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);

        // SAFETY: command buffer reseteado; destino y depth vivos del tamaño
        // asegurado; synchronization2 activo.
        unsafe {
            device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            let color_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            let depth_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS)
                .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(depth.image)
                .subresource_range(depth_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(&[color_barrier, depth_barrier]),
            );

            let color_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [0.0, 0.0, 0.0, 1.0],
                    },
                });
            let depth_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(depth.view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: 0.0, // reverse-Z: lejos = 0
                        stencil: 0,
                    },
                });
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&color_attachment))
                .depth_attachment(&depth_attachment);
            device.cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.picking_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.picking_pipeline.layout,
                0,
                slice::from_ref(&self.descriptor_sets[frame]),
                &[],
            );
            for (pick, (mesh_ok, _)) in items.iter().zip(valid_items.iter()) {
                if !mesh_ok {
                    continue;
                }
                let Some(mesh) = self.meshes.get_by_key(&pick.item.mesh) else {
                    continue;
                };
                let push = PushConstants {
                    model: pick.item.model,
                    color: [
                        pick.id[0] as f32 / 255.0,
                        pick.id[1] as f32 / 255.0,
                        pick.id[2] as f32 / 255.0,
                        1.0,
                    ],
                    uv_transform: [1.0, 1.0, 0.0, 0.0],
                    uv_rotation: 0.0,
                    pbr_enabled: 0,
                    occlusion_strength: 0.0,
                    alpha_mode: 0,
                    alpha_cutoff: 0.5,
                    metallic_factor: 0.0,
                    roughness_factor: 0.0,
                    normal_scale: 1.0,
                };
                let bytes: &[u8] = slice::from_raw_parts(
                    &push as *const PushConstants as *const u8,
                    std::mem::size_of::<PushConstants>(),
                );
                device.cmd_push_constants(
                    command_buffer,
                    self.picking_pipeline.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytes,
                );
                device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    slice::from_ref(&mesh.vertex.buffer),
                    &[0],
                );
                device.cmd_bind_index_buffer(
                    command_buffer,
                    mesh.index.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                device.cmd_draw_indexed(command_buffer, mesh.index_count, 1, 0, 0, 0);
            }

            device.cmd_end_rendering(command_buffer);

            if let Some(buffer) = readback {
                let to_transfer = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(color_range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(slice::from_ref(&to_transfer)),
                );
                let copy = vk::BufferImageCopy::default()
                    .buffer_offset(0)
                    .buffer_row_length(row_pitch / 4)
                    .buffer_image_height(extent.height)
                    .image_subresource(
                        vk::ImageSubresourceLayers::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .mip_level(0)
                            .base_array_layer(0)
                            .layer_count(1),
                    )
                    .image_offset(vk::Offset3D::default())
                    .image_extent(extent.into());
                device.cmd_copy_image_to_buffer(
                    command_buffer,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    slice::from_ref(&copy),
                );
                let back = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                    .dst_access_mask(vk::AccessFlags2::NONE)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(color_range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&back)),
                );
            } else {
                let to_read = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(color_range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
                );
            }

            device.end_command_buffer(command_buffer)?;
        }
        Ok(())
    }

    /// Destino de composición (D87): mismo formato que la escena, sin
    /// depth (el pass es a pantalla completa sin profundidad).
    fn ensure_composite_target(&mut self, width: u32, height: u32) -> Result<()> {
        let extent = vk::Extent2D { width, height };
        if self
            .composite_target
            .as_ref()
            .is_some_and(|target| target.extent == extent && target.format == self.format)
        {
            return Ok(());
        }
        // SAFETY: sin trabajo en vuelo antes de destruir el destino viejo.
        unsafe { self.ctx.device.device_wait_idle()? };
        self.destroy_composite_target()?;
        self.composite_target = Some(self.make_color_target(self.format, extent)?);
        Ok(())
    }

    /// Destruye el destino de composición. Exige `wait_idle` previo.
    fn destroy_composite_target(&mut self) -> Result<()> {
        if let Some(target) = self.composite_target.take() {
            // SAFETY: sin trabajo en vuelo (wait_idle del llamador).
            unsafe {
                self.ctx.device.destroy_image_view(target.view, None);
                self.ctx.device.destroy_image(target.image, None);
            }
            self.allocator.free_image(target.allocation)?;
        }
        Ok(())
    }

    /// Destino HDR por frame (RGBA16F) para la escena lineal.
    fn ensure_scene_hdr_target(&mut self, frame: usize, width: u32, height: u32) -> Result<()> {
        let extent = vk::Extent2D { width, height };
        let hdr_format = vk::Format::R16G16B16A16_SFLOAT;
        if self.scene_hdr_targets[frame]
            .as_ref()
            .is_some_and(|t| t.extent == extent && t.format == hdr_format)
        {
            return Ok(());
        }
        unsafe { self.ctx.device.device_wait_idle()? };
        if let Some(target) = self.scene_hdr_targets[frame].take() {
            unsafe {
                self.ctx.device.destroy_image_view(target.view, None);
                self.ctx.device.destroy_image(target.image, None);
            }
            self.allocator.free_image(target.allocation)?;
        }
        // Crear imagen HDR.
        let features = unsafe {
            self.ctx
                .instance
                .get_physical_device_format_properties(self.ctx.physical_device, hdr_format)
                .optimal_tiling_features
        };
        let needed = vk::FormatFeatureFlags::COLOR_ATTACHMENT
            | vk::FormatFeatureFlags::SAMPLED_IMAGE
            | vk::FormatFeatureFlags::TRANSFER_SRC;
        if !features.contains(needed) {
            return Err(RhiError::MissingRequirement(format!(
                "R16G16B16A16_SFLOAT no soporta {needed:?} (tiene {features:?})"
            )));
        }
        let target = self.make_color_target(hdr_format, extent)?;
        self.scene_hdr_targets[frame] = Some(target);
        Ok(())
    }

    /// Apunta el set de composición a la escena y la silueta actuales (en
    /// `SHADER_READ_ONLY_OPTIMAL`, el layout en que quedan tras sus pases).
    /// Se llama antes de grabar, con la GPU esperando en el fence del slot.
    fn update_composite_descriptors(&self, _frame: usize) {
        let scene = self
            .offscreen
            .as_ref()
            .expect("destino offscreen asegurado arriba");
        let mask = self
            .picking_target
            .as_ref()
            .expect("destino de picking asegurado arriba");
        let infos = [
            vk::DescriptorImageInfo::default()
                .image_view(scene.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
            vk::DescriptorImageInfo::default()
                .image_view(mask.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
        ];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.composite_set)
                .dst_binding(0)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&infos[0])),
            vk::WriteDescriptorSet::default()
                .dst_set(self.composite_set)
                .dst_binding(1)
                .descriptor_count(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&infos[1])),
        ];
        // SAFETY: set vivo y sin submits en vuelo que lo lean (fence del
        // slot ya esperado); vistas vivas en el layout escrito.
        unsafe { self.ctx.device.update_descriptor_sets(&writes, &[]) };
    }

    /// Graba la silueta perpetua (D94): solo el ítem dado, con su color
    /// plano, sin attachment de profundidad ni test — su proyección
    /// completa, aunque esté tapada — y deja la imagen en
    /// `SHADER_READ_ONLY_OPTIMAL` para la composición.
    unsafe fn record_silhouette(
        &self,
        frame: usize,
        image: vk::Image,
        view: vk::ImageView,
        extent: vk::Extent2D,
        item: &PickItem,
    ) -> Result<()> {
        let device = &self.ctx.device;
        let command_buffer = self.command_buffers[frame];
        let color_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);

        // SAFETY: command buffer reseteado; destino vivo; synchronization2.
        unsafe {
            device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            let to_attachment = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&to_attachment)),
            );

            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [0.0, 0.0, 0.0, 1.0],
                    },
                });
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&attachment));
            device.cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.picking_pipeline_flat.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.picking_pipeline_flat.layout,
                0,
                slice::from_ref(&self.descriptor_sets[frame]),
                &[],
            );
            if let Some(mesh) = self.meshes.get_by_key(&item.item.mesh) {
                let push = PushConstants {
                    model: item.item.model,
                    color: [
                        item.id[0] as f32 / 255.0,
                        item.id[1] as f32 / 255.0,
                        item.id[2] as f32 / 255.0,
                        1.0,
                    ],
                    uv_transform: [1.0, 1.0, 0.0, 0.0],
                    uv_rotation: 0.0,
                    pbr_enabled: 0,
                    occlusion_strength: 0.0,
                    alpha_mode: 0,
                    alpha_cutoff: 0.5,
                    metallic_factor: 0.0,
                    roughness_factor: 0.0,
                    normal_scale: 1.0,
                };
                let bytes: &[u8] = slice::from_raw_parts(
                    &push as *const PushConstants as *const u8,
                    std::mem::size_of::<PushConstants>(),
                );
                device.cmd_push_constants(
                    command_buffer,
                    self.picking_pipeline_flat.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytes,
                );
                device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    slice::from_ref(&mesh.vertex.buffer),
                    &[0],
                );
                device.cmd_bind_index_buffer(
                    command_buffer,
                    mesh.index.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                device.cmd_draw_indexed(command_buffer, mesh.index_count, 1, 0, 0, 0);
            }
            device.cmd_end_rendering(command_buffer);

            let to_read = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
            );

            device.end_command_buffer(command_buffer)?;
        }
        Ok(())
    }

    /// Graba el pass de composición: pantalla completa sobre el destino
    /// de salida, copia a `readback` y vuelta a `COLOR_ATTACHMENT_OPTIMAL`.
    #[allow(clippy::too_many_arguments)] // destino + frame, igual que `record`
    unsafe fn record_composite(
        &self,
        frame: usize,
        image: vk::Image,
        view: vk::ImageView,
        extent: vk::Extent2D,
        push: &CompositePush,
        readback: &GpuBuffer,
        row_pitch: u32,
    ) -> Result<()> {
        let device = &self.ctx.device;
        let command_buffer = self.command_buffers[frame];
        let color_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);

        // SAFETY: command buffer reseteado; destino vivo; escena y máscara
        // en SHADER_READ_ONLY por sus barreras de fin de pase.
        unsafe {
            device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            let to_attachment = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&to_attachment)),
            );

            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [0.0, 0.0, 0.0, 1.0],
                    },
                });
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&attachment));
            device.cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.composite_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.composite_pipeline.layout,
                0,
                slice::from_ref(&self.composite_set),
                &[],
            );
            let bytes: &[u8] = slice::from_raw_parts(
                push as *const CompositePush as *const u8,
                std::mem::size_of::<CompositePush>(),
            );
            device.cmd_push_constants(
                command_buffer,
                self.composite_pipeline.layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                bytes,
            );
            device.cmd_draw(command_buffer, 3, 1, 0, 0);
            device.cmd_end_rendering(command_buffer);

            let to_transfer = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_transfer)),
            );
            let copy = vk::BufferImageCopy::default()
                .buffer_offset(0)
                .buffer_row_length(row_pitch / 4)
                .buffer_image_height(extent.height)
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .mip_level(0)
                        .base_array_layer(0)
                        .layer_count(1),
                )
                .image_offset(vk::Offset3D::default())
                .image_extent(extent.into());
            device.cmd_copy_image_to_buffer(
                command_buffer,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                readback.buffer,
                slice::from_ref(&copy),
            );
            let back = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&back)),
            );

            device.end_command_buffer(command_buffer)?;
        }
        Ok(())
    }

    /// Graba barreras, push constants, draw indexado y copia opcional.
    #[allow(clippy::too_many_arguments)] // parámetros del frame + lista de validez
    #[allow(clippy::too_many_arguments)] // destino + frame, igual que antes
    unsafe fn record(
        &self,
        frame: usize,
        scene_image: vk::Image,
        scene_view: vk::ImageView,
        final_image: vk::Image,
        final_view: vk::ImageView,
        final_old_layout: vk::ImageLayout,
        depth: &DepthImage,
        extent: vk::Extent2D,
        final_layout: vk::ImageLayout,
        readback: Option<&GpuBuffer>,
        shadow_readback: Option<&GpuBuffer>,
        shadow_lights: &[(usize, Mat4)],
        row_pitch: u32,
        view_proj: Mat4,
        eye: Vec3,
        show_helpers: bool,
        draw_items: &[DrawItem],
        valid_items: &[(bool, bool)],
    ) -> Result<()> {
        let device = &self.ctx.device;
        let command_buffer = self.command_buffers[frame];
        let color_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);
        let depth_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::DEPTH)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);

        // Lista de modelos a dibujar (la construye el llamador desde la escena).
        // SAFETY: command buffer reseteado; imágenes del swapchain/depth actuales;
        // synchronization2 activo.
        unsafe {
            device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            // Pases de sombras ANTES del pase principal (4c.1/D75, 4e
            // revisión): uno por luz con slot, cada uno en su mapa. No
            // cambian la imagen por sí mismos, pero los mapas que
            // escriben los muestrea el pase principal en este frame.
            // El volcado lee solo el slot 0 (la primera luz con sombra).
            for (slot, light_view_proj) in shadow_lights {
                self.record_shadow_pass(
                    command_buffer,
                    frame,
                    *slot,
                    draw_items,
                    valid_items,
                    *light_view_proj,
                    if *slot == 0 { shadow_readback } else { None },
                )?;
            }

            let color_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(scene_image)
                .subresource_range(color_range);
            let depth_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS)
                .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(depth.image)
                .subresource_range(depth_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(&[color_barrier, depth_barrier]),
            );

            let color_clear = vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0.39, 0.58, 0.93, 1.0],
                },
            };
            let depth_clear = vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 0.0, // reverse-Z: lejos = 0
                    stencil: 0,
                },
            };
            let color_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(scene_view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(color_clear);
            let depth_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(depth.view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(depth_clear);
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&color_attachment))
                .depth_attachment(&depth_attachment);
            device.cmd_begin_rendering(command_buffer, &rendering);

            // Viewport positivo: la proyección de glam para Vulkan ya es Y-down
            // (D28). Ocupa toda la ventana; el aspect ratio está en la proyección.
            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            // Fondo del mundo primero (sin depth): la escena se dibuja encima.
            self.draw_background(command_buffer, self.descriptor_sets[frame]);
            // Clasificación por modo de alfa: Opaque/Mask van al pipeline
            // opaco (con escritura de profundidad); Blend va a la cola
            // transparente que se dibuja después, ordenada de atrás hacia
            // delante por sub-malla/draw call (sin OIT por triángulo).
            struct PendingDraw {
                item_index: usize,
                sub: SubMesh,
                material: Handle<Material>,
                distance_sq: f32,
            }
            let mut opaque_draws: Vec<PendingDraw> = Vec::new();
            let mut transparent_draws: Vec<PendingDraw> = Vec::new();
            for (item_index, (item, (mesh_ok, material_ok))) in
                draw_items.iter().zip(valid_items.iter()).enumerate()
            {
                if !mesh_ok {
                    continue;
                }
                // `resolve_items` ya comprobó generación y avisó si era inválido.
                let mesh = match self.meshes.get_by_key(&item.mesh) {
                    Some(mesh) => mesh,
                    None => continue,
                };
                // Sub-mallas por material (D155): si no hay, un solo bloque.
                let subs: Vec<SubMesh> = if mesh.sub_meshes.is_empty() {
                    vec![SubMesh {
                        index_offset: 0,
                        index_count: mesh.index_count,
                        material_index: 0,
                    }]
                } else {
                    mesh.sub_meshes.clone()
                };
                let use_mesh_materials = !mesh.materials.is_empty();
                let center_world = item
                    .model
                    .transform_point3((mesh.bounds.min + mesh.bounds.max) * 0.5);
                let distance_sq = (center_world - eye).length_squared();
                for sub in subs {
                    if mesh.sub_meshes.is_empty() && !material_ok {
                        continue;
                    }
                    let mat_handle = if use_mesh_materials {
                        mesh.materials
                            .get(sub.material_index)
                            .cloned()
                            .unwrap_or(item.material.clone())
                    } else {
                        item.material.clone()
                    };
                    let Some(material) = self.materials.get_by_key(&mat_handle) else {
                        continue;
                    };
                    let pending = PendingDraw {
                        item_index,
                        sub,
                        material: mat_handle,
                        distance_sq,
                    };
                    match material.alpha_mode {
                        AlphaMode::Blend => transparent_draws.push(pending),
                        AlphaMode::Opaque | AlphaMode::Mask => opaque_draws.push(pending),
                    }
                }
            }

            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline.layout,
                0,
                slice::from_ref(&self.descriptor_sets[frame]),
                &[],
            );
            let draw_pending = |pending: &PendingDraw| -> Result<()> {
                let item = &draw_items[pending.item_index];
                let Some(mesh) = self.meshes.get_by_key(&item.mesh) else {
                    return Ok(());
                };
                let Some(material) = self.materials.get_by_key(&pending.material) else {
                    return Ok(());
                };
                let pipeline = match material.alpha_mode {
                    AlphaMode::Blend => self.pipeline.transparent_pipeline,
                    AlphaMode::Opaque | AlphaMode::Mask => {
                        if material.double_sided {
                            self.pipeline.double_sided_pipeline
                        } else {
                            self.pipeline.pipeline
                        }
                    }
                };
                device.cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::GRAPHICS, pipeline);
                let push = PushConstants {
                    model: item.model,
                    color: material.color,
                    uv_transform: [
                        material.uv_tiling[0],
                        material.uv_tiling[1],
                        material.uv_offset[0],
                        material.uv_offset[1],
                    ],
                    uv_rotation: material.uv_rotation,
                    pbr_enabled: if self.pbr_enabled { 1 } else { 0 },
                    occlusion_strength: material.occlusion_strength,
                    alpha_mode: material.alpha_mode as u32,
                    alpha_cutoff: material.alpha_cutoff,
                    metallic_factor: material.metallic_factor,
                    roughness_factor: material.roughness_factor,
                    normal_scale: material.normal_scale,
                };
                let bytes: &[u8] = slice::from_raw_parts(
                    &push as *const PushConstants as *const u8,
                    std::mem::size_of::<PushConstants>(),
                );
                device.cmd_push_constants(
                    command_buffer,
                    self.pipeline.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytes,
                );
                device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline.layout,
                    1,
                    slice::from_ref(&material.set),
                    &[],
                );
                device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline.layout,
                    2,
                    slice::from_ref(&self.ibl_set),
                    &[],
                );
                device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    slice::from_ref(&mesh.vertex.buffer),
                    &[0],
                );
                device.cmd_bind_index_buffer(
                    command_buffer,
                    mesh.index.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                device.cmd_draw_indexed(
                    command_buffer,
                    pending.sub.index_count,
                    1,
                    pending.sub.index_offset,
                    0,
                    0,
                );
                Ok(())
            };
            for pending in &opaque_draws {
                draw_pending(pending)?;
            }
            if !transparent_draws.is_empty() {
                // Más lejos primero: cada capa se mezcla sobre lo ya dibujado.
                transparent_draws.sort_by(|a, b| b.distance_sq.total_cmp(&a.distance_sq));
                device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline.transparent_pipeline,
                );
                for pending in &transparent_draws {
                    draw_pending(pending)?;
                }
            }

            if show_helpers && !self.no_helpers {
                if !self.no_grid {
                    self.draw_grid(command_buffer, view_proj, self.descriptor_sets[frame]);
                }
                self.draw_lines(command_buffer, self.descriptor_sets[frame]);
            }
            // UI diegética 3D (D134, 5c.4b): dentro del pase 3D, con test de
            // profundidad contra la geometría ya dibujada (los muros la ocluyen).
            self.draw_ui3d(command_buffer, frame);

            device.cmd_end_rendering(command_buffer);

            // La escena queda en SHADER_READ_ONLY para el tonemap.
            let to_readonly = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(scene_image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_readonly)),
            );

            // Pase de tonemap + UI 2D sobre el destino final (sRGB).
            let final_color_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(final_old_layout)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(final_image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&final_color_barrier)),
            );

            let color_clear = vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0.0, 0.0, 0.0, 1.0],
                },
            };
            let color_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(final_view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(color_clear);
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&color_attachment));
            device.cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));

            // Tonemap fullscreen.
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.tonemap_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.tonemap_pipeline.layout,
                0,
                slice::from_ref(&self.tonemap_sets[frame]),
                &[],
            );
            let exposure = self.exposure;
            let push = [exposure, 0.0f32, 0.0, 0.0];
            let push_bytes: &[u8] =
                unsafe { slice::from_raw_parts(push.as_ptr() as *const u8, 16) };
            device.cmd_push_constants(
                command_buffer,
                self.tonemap_pipeline.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                push_bytes,
            );
            device.cmd_draw(command_buffer, 3, 1, 0, 0);

            // UI 2D encima.
            self.draw_ui(command_buffer, frame);

            device.cmd_end_rendering(command_buffer);

            // Readback desde el destino final (sRGB, 4 bytes/px).
            let (source_stage, source_access, source_layout) = if let Some(buffer) = readback {
                let to_transfer = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(final_image)
                    .subresource_range(color_range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(slice::from_ref(&to_transfer)),
                );

                let copy = vk::BufferImageCopy::default()
                    .buffer_offset(0)
                    .buffer_row_length(row_pitch / 4)
                    .buffer_image_height(extent.height)
                    .image_subresource(
                        vk::ImageSubresourceLayers::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .mip_level(0)
                            .base_array_layer(0)
                            .layer_count(1),
                    )
                    .image_offset(vk::Offset3D::default())
                    .image_extent(extent.into());
                device.cmd_copy_image_to_buffer(
                    command_buffer,
                    final_image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    slice::from_ref(&copy),
                );
                (
                    vk::PipelineStageFlags2::TRANSFER,
                    vk::AccessFlags2::TRANSFER_READ,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                )
            } else {
                (
                    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                    vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                )
            };

            let final_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(source_stage)
                .src_access_mask(source_access)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(source_layout)
                .new_layout(final_layout)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(final_image)
                .subresource_range(color_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&final_barrier)),
            );

            device.end_command_buffer(command_buffer)?;
        }
        Ok(())
    }

    /// Graba el pase de profundidad desde una luz en el mapa del slot
    /// `slot` del frame `frame` (D75, 4e revisión) y, si `readback`
    /// existe, copia el mapa a ese buffer.
    ///
    /// `light_view_proj` lo calcula el llamador con `gn_math::light_view_proj`
    /// a partir de la dirección de la luz y la caja de la escena, para que el
    /// pase y el muestreo del shader usen exactamente la misma matriz.
    #[allow(clippy::too_many_arguments)]
    unsafe fn record_shadow_pass(
        &self,
        command_buffer: vk::CommandBuffer,
        frame: usize,
        slot: usize,
        draw_items: &[DrawItem],
        valid_items: &[(bool, bool)],
        light_view_proj: Mat4,
        readback: Option<&GpuBuffer>,
    ) -> Result<()> {
        let Some(shadow) = self.shadow_images[slot][frame].as_ref() else {
            return Ok(());
        };
        self.shadow_passes.set(self.shadow_passes.get() + 1);
        let device = &self.ctx.device;

        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::DEPTH)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);
        let extent = vk::Extent2D {
            width: SHADOW_MAP_SIZE,
            height: SHADOW_MAP_SIZE,
        };

        // SAFETY: command buffer en grabación; imagen del mapa de sombras viva;
        // synchronization2 activo.
        unsafe {
            let to_attachment = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .dst_stage_mask(
                    vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                        | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                )
                .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(shadow.image)
                .subresource_range(range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&to_attachment)),
            );

            // Depth estándar (no reverse-Z): clear al fondo (1.0).
            let clear = vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 1.0,
                    stencil: 0,
                },
            };
            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(shadow.view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(clear);
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent,
                })
                .layer_count(1)
                .depth_attachment(&attachment);
            device.cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(0.0)
                .y(0.0)
                .width(extent.width as f32)
                .height(extent.height as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.shadow_pipeline.pipeline,
            );
            for (item, (mesh_ok, _)) in draw_items.iter().zip(valid_items.iter()) {
                if !mesh_ok {
                    continue;
                }
                let Some(mesh) = self.meshes.get_by_key(&item.mesh) else {
                    continue;
                };
                let subs: Vec<SubMesh> = if mesh.sub_meshes.is_empty() {
                    vec![SubMesh {
                        index_offset: 0,
                        index_count: mesh.index_count,
                        material_index: 0,
                    }]
                } else {
                    mesh.sub_meshes.clone()
                };
                let use_mesh_materials = !mesh.materials.is_empty();
                for sub in subs {
                    // El vidrio (Blend) no proyecta sombra; Mask y Opaque sí.
                    let mat_handle = if use_mesh_materials {
                        mesh.materials
                            .get(sub.material_index)
                            .cloned()
                            .unwrap_or(item.material.clone())
                    } else {
                        item.material.clone()
                    };
                    let alpha_mode = self
                        .materials
                        .get_by_key(&mat_handle)
                        .map(|material| material.alpha_mode)
                        .unwrap_or(AlphaMode::Opaque);
                    if alpha_mode == AlphaMode::Blend {
                        continue;
                    }
                    let push = ShadowPush {
                        model: item.model,
                        light_view_proj,
                    };
                    let bytes: &[u8] = slice::from_raw_parts(
                        &push as *const ShadowPush as *const u8,
                        std::mem::size_of::<ShadowPush>(),
                    );
                    device.cmd_push_constants(
                        command_buffer,
                        self.shadow_pipeline.layout,
                        vk::ShaderStageFlags::VERTEX,
                        0,
                        bytes,
                    );
                    device.cmd_bind_vertex_buffers(
                        command_buffer,
                        0,
                        slice::from_ref(&mesh.vertex.buffer),
                        &[0],
                    );
                    device.cmd_bind_index_buffer(
                        command_buffer,
                        mesh.index.buffer,
                        0,
                        vk::IndexType::UINT32,
                    );
                    device.cmd_draw_indexed(
                        command_buffer,
                        sub.index_count,
                        1,
                        sub.index_offset,
                        0,
                        0,
                    );
                }
            }
            device.cmd_end_rendering(command_buffer);

            let to_read = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
                .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .old_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(shadow.image)
                .subresource_range(range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
            );

            if let Some(buffer) = readback {
                let to_transfer = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(shadow.image)
                    .subresource_range(range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(slice::from_ref(&to_transfer)),
                );
                let copy = vk::BufferImageCopy::default()
                    .buffer_offset(0)
                    .buffer_row_length(0)
                    .buffer_image_height(0)
                    .image_subresource(
                        vk::ImageSubresourceLayers::default()
                            .aspect_mask(vk::ImageAspectFlags::DEPTH)
                            .mip_level(0)
                            .base_array_layer(0)
                            .layer_count(1),
                    )
                    .image_offset(vk::Offset3D::default())
                    .image_extent(vk::Extent3D {
                        width: SHADOW_MAP_SIZE,
                        height: SHADOW_MAP_SIZE,
                        depth: 1,
                    });
                device.cmd_copy_image_to_buffer(
                    command_buffer,
                    shadow.image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    slice::from_ref(&copy),
                );
                let back = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(shadow.image)
                    .subresource_range(range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&back)),
                );
            }
        }
        Ok(())
    }

    /// Dibuja el fondo con degradado del horizonte (triángulo a
    /// pantalla completa, sin depth).
    fn draw_background(
        &self,
        command_buffer: vk::CommandBuffer,
        descriptor_set: vk::DescriptorSet,
    ) {
        let device = &self.ctx.device;
        unsafe {
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.background_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.background_pipeline.layout,
                0,
                slice::from_ref(&descriptor_set),
                &[],
            );
            device.cmd_draw(command_buffer, 3, 1, 0, 0);
        }
    }

    /// Dibuja la rejilla infinita por shader: triángulo de pantalla completa
    /// que corta el rayo de cada píxel con el plano Y=0.
    fn draw_grid(
        &self,
        command_buffer: vk::CommandBuffer,
        view_proj: Mat4,
        descriptor_set: vk::DescriptorSet,
    ) {
        let device = &self.ctx.device;
        let inv_view_proj = view_proj.inverse();
        let bytes: &[u8] = unsafe {
            slice::from_raw_parts(
                &inv_view_proj as *const Mat4 as *const u8,
                std::mem::size_of::<Mat4>(),
            )
        };
        unsafe {
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.grid_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.grid_pipeline.layout,
                0,
                slice::from_ref(&descriptor_set),
                &[],
            );
            device.cmd_push_constants(
                command_buffer,
                self.grid_pipeline.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                bytes,
            );
            device.cmd_draw(command_buffer, 3, 1, 0, 0);
        }
    }

    /// Dibuja rejilla + gizmo con el pipeline de líneas.
    fn draw_lines(&self, command_buffer: vk::CommandBuffer, descriptor_set: vk::DescriptorSet) {
        let device = &self.ctx.device;
        let model = Mat4::IDENTITY;
        let bytes: &[u8] = unsafe {
            slice::from_raw_parts(
                &model as *const Mat4 as *const u8,
                std::mem::size_of::<Mat4>(),
            )
        };
        unsafe {
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.line_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.line_pipeline.layout,
                0,
                slice::from_ref(&descriptor_set),
                &[],
            );
            device.cmd_push_constants(
                command_buffer,
                self.line_pipeline.layout,
                vk::ShaderStageFlags::VERTEX,
                0,
                bytes,
            );
            device.cmd_bind_vertex_buffers(
                command_buffer,
                0,
                slice::from_ref(
                    &self
                        .line_vertex_buffer
                        .as_ref()
                        .expect("line vertex buffer")
                        .buffer,
                ),
                &[0],
            );
            device.cmd_draw(command_buffer, self.line_vertex_count as u32, 1, 0, 0);
        }
    }

    /// Fija los elementos de UI del siguiente render. El renderer los ordena
    /// por capa y orden jerárquico y descarta los invisibles.
    pub fn set_ui_items(&mut self, items: &[UiItem]) {
        self.ui_items.clear();
        self.ui_items.extend_from_slice(items);
    }

    /// Construye los vértices de UI diegética 3D a partir de los elementos
    /// resueltos por el anfitrión, reutilizando el atlas (glifos/imágenes).
    /// Devuelve la lista lista para `set_ui3d_vertices`.
    pub fn build_ui3d_vertices(&mut self, items: &[Ui3dItem]) -> Vec<Ui3dVertex> {
        self.ui_atlas.build_3d_vertices(items)
    }

    /// Fija los vértices de UI diegética 3D del siguiente render (D134). Se
    /// suben a un buffer por frame en vuelo y se dibujan dentro del pase 3D
    /// con test de profundidad activo.
    pub fn set_ui3d_vertices(&mut self, vertices: Vec<Ui3dVertex>) {
        self.ui3d_vertices = vertices;
    }

    /// Copia una imagen RGBA al atlas de UI (una vez por clave). El anfitrión
    /// la decodifica del proyecto; el renderer la cachea sin recargarla por
    /// frame. Devuelve si la imagen entró (o ya estaba).
    pub fn upload_ui_texture(&mut self, key: &str, width: u32, height: u32, rgba: &[u8]) -> bool {
        self.ui_atlas.add_image(key, width, height, rgba)
    }

    /// ¿La textura de UI ya está en el atlas? Evita volver a copiar sus bytes.
    pub fn has_ui_texture(&self, key: &str) -> bool {
        self.ui_atlas.has_image(key)
    }

    /// Genera los vértices del frame y sube a VRAM el atlas si cambió.
    fn prepare_ui(&mut self, frame: usize, width: u32, height: u32) -> Result<()> {
        let vertices = self.ui_atlas.build_vertices(&self.ui_items, width, height);
        self.ui_vertex_count = vertices.len() as u32;
        if vertices.is_empty() {
            return Ok(());
        }
        let bytes = ui_vertices_bytes(&vertices);
        let needed = bytes.len() as u64;
        let recreate = self.ui_vertex_buffers[frame]
            .as_ref()
            .is_none_or(|buffer| buffer.size < needed);
        if recreate {
            if let Some(buffer) = self.ui_vertex_buffers[frame].take() {
                self.allocator.destroy_buffer(buffer)?;
            }
            let capacity = needed.next_power_of_two().max(64 * 1024);
            self.ui_vertex_buffers[frame] = Some(self.allocator.create_buffer(
                capacity,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                MemoryLocation::CpuToGpu,
            )?);
        }
        if let Some(buffer) = &mut self.ui_vertex_buffers[frame] {
            self.allocator.write_bytes(buffer, &bytes)?;
        }
        self.ensure_ui_atlas()?;
        Ok(())
    }

    /// Sube los vértices de UI diegética 3D al buffer del frame en vuelo y
    /// asegura el atlas (bindings 0/1 del set 3D) antes de grabar el pase.
    fn prepare_ui3d(&mut self, frame: usize) -> Result<()> {
        self.ui3d_vertex_count = self.ui3d_vertices.len() as u32;
        if self.ui3d_vertices.is_empty() {
            return Ok(());
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.ui3d_vertices);
        let needed = bytes.len() as u64;
        let recreate = self.ui3d_vertex_buffers[frame]
            .as_ref()
            .is_none_or(|buffer| buffer.size < needed);
        if recreate {
            if let Some(buffer) = self.ui3d_vertex_buffers[frame].take() {
                self.allocator.destroy_buffer(buffer)?;
            }
            let capacity = needed.next_power_of_two().max(64 * 1024);
            self.ui3d_vertex_buffers[frame] = Some(self.allocator.create_buffer(
                capacity,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                MemoryLocation::CpuToGpu,
            )?);
        }
        if let Some(buffer) = &mut self.ui3d_vertex_buffers[frame] {
            self.allocator.write_bytes(buffer, bytes)?;
        }
        self.ensure_ui_atlas()?;
        Ok(())
    }

    /// Escribe el `view_proj` de la cámara en el UBO de la UI diegética 3D.
    fn write_ui3d_view_proj(&mut self, view_proj: &[f32; 16]) -> Result<()> {
        let ubo = self
            .ui3d_ubo
            .as_mut()
            .expect("UBO de la UI diegética creado en Renderer::new_inner");
        self.allocator
            .write_bytes(ubo, bytemuck::bytes_of(view_proj))
    }

    /// Recrea la textura del atlas en VRAM si hay glifos o imágenes nuevos.
    /// La textura anterior puede estar en vuelo: se espera a la GPU antes de
    /// destruirla (el atlas solo cambia al rasterizar contenido nuevo).
    fn ensure_ui_atlas(&mut self) -> Result<()> {
        let Some(pixels) = self.ui_atlas.dirty_pixels() else {
            return Ok(());
        };
        // SAFETY: se vacía la GPU antes de destruir la textura vieja.
        unsafe { self.ctx.device.device_wait_idle()? };
        if let Some(texture) = self.ui_texture.take() {
            destroy_texture(&self.ctx, &mut self.allocator, texture)?;
        }
        let size = self.ui_atlas.size();
        let texture = create_texture(
            &self.ctx,
            &mut self.allocator,
            size,
            size,
            &pixels,
            vk::Format::R8G8B8A8_UNORM,
        )?;
        let image_info = vk::DescriptorImageInfo::default()
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image_view(texture.view);
        let sampler_info = vk::DescriptorImageInfo::default().sampler(self.ui_sampler);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.ui_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(self.ui_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
            // El set de la UI diegética comparte el atlas (bindings 0/1); su
            // binding 2 (UBO view_proj) se escribe al crear el renderer.
            vk::WriteDescriptorSet::default()
                .dst_set(self.ui3d_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(slice::from_ref(&image_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(self.ui3d_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(slice::from_ref(&sampler_info)),
        ];
        // SAFETY: sets y textura vivos; sin trabajo en vuelo (esperado arriba).
        unsafe {
            self.ctx.device.update_descriptor_sets(&writes, &[]);
        }
        self.ui_texture = Some(texture);
        Ok(())
    }

    /// Dibuja la UI acumulada con el pipeline 2D (sin profundidad, encima del 3D).
    fn draw_ui(&self, command_buffer: vk::CommandBuffer, frame: usize) {
        if self.ui_vertex_count == 0 {
            return;
        }
        let Some(buffer) = &self.ui_vertex_buffers[frame] else {
            return;
        };
        let device = &self.ctx.device;
        // SAFETY: pipeline, set y buffer vivos; grabado en el pase actual.
        unsafe {
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.ui_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.ui_pipeline.layout,
                0,
                slice::from_ref(&self.ui_set),
                &[],
            );
            device.cmd_bind_vertex_buffers(
                command_buffer,
                0,
                slice::from_ref(&buffer.buffer),
                &[0],
            );
            device.cmd_draw(command_buffer, self.ui_vertex_count, 1, 0, 0);
        }
    }

    /// Dibuja la UI diegética 3D con `Ui3dPipeline` (D134): mismo atlas y
    /// vértices ya en mundo; dentro del pase 3D, con test de profundidad.
    fn draw_ui3d(&self, command_buffer: vk::CommandBuffer, frame: usize) {
        if self.ui3d_vertex_count == 0 {
            return;
        }
        let Some(buffer) = &self.ui3d_vertex_buffers[frame] else {
            return;
        };
        let device = &self.ctx.device;
        // SAFETY: pipeline, set y buffer vivos; grabado en el pase 3D actual.
        unsafe {
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.ui3d_pipeline.pipeline,
            );
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.ui3d_pipeline.layout,
                0,
                slice::from_ref(&self.ui3d_set),
                &[],
            );
            device.cmd_bind_vertex_buffers(
                command_buffer,
                0,
                slice::from_ref(&buffer.buffer),
                &[0],
            );
            device.cmd_draw(command_buffer, self.ui3d_vertex_count, 1, 0, 0);
        }
    }

    /// BGR→RGB y quita padding. Los bytes ya están en sRGB.
    /// `force_opaque_alpha`: el readback offscreen del editor fuerza alfa
    /// 255 (D82) porque la rejilla escribe alfa 0 fuera de sus líneas y
    /// egui premultiplica al subir la textura, dejando ver el panel; el
    /// camino de swapchain no lo fuerza para no tocar los PNG de captura.
    fn convert_capture(
        raw: Vec<u8>,
        row_pitch: u32,
        extent: vk::Extent2D,
        format: vk::Format,
        force_opaque_alpha: bool,
    ) -> CapturedImage {
        let width = extent.width;
        let height = extent.height;
        let bgra = matches!(
            format,
            vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM
        );
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        let row_bytes = (width * 4) as usize;
        for y in 0..height {
            let row = &raw[(y * row_pitch) as usize..((y + 1) * row_pitch) as usize];
            let row = &row[..row_bytes];
            if bgra {
                // Swapchain (capturas puntuales): intercambio R/B por píxel.
                for pixel in row.chunks(4) {
                    let alpha = if force_opaque_alpha { 255 } else { pixel[3] };
                    rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
                }
            } else {
                // RGBA (offscreen del editor, por frame): copia por filas.
                // El bucle por píxel medía ~90 ms/frame en debug a 980x780
                // (D82); la copia por filas baja a ~1 ms.
                let start = rgba.len();
                rgba.extend_from_slice(row);
                if force_opaque_alpha {
                    let mut index = start + 3;
                    while index < rgba.len() {
                        rgba[index] = 255;
                        index += 4;
                    }
                }
            }
        }
        let center_index = ((height / 2 * width + width / 2) * 4) as usize;
        let center = [
            rgba[center_index],
            rgba[center_index + 1],
            rgba[center_index + 2],
            rgba[center_index + 3],
        ];
        CapturedImage {
            width,
            height,
            rgba,
            center,
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let device = &self.ctx.device;
        // SAFETY: sin submits en vuelo tras device_wait_idle.
        unsafe {
            device
                .device_wait_idle()
                .expect("device_wait_idle falló al cerrar");
            // Todo lo que quede en los almacenes se recoge tras el wait_idle.
            let leftover_meshes = self.meshes.collect_all();
            let leftover_materials = self.materials.collect_all();
            let leftover_textures = self.textures.collect_all();
            // Medimos ANTES de liberar el resto de recursos (comparable a "base").
            self.log_resource_stats(
                "cierre",
                leftover_meshes.len() as u64,
                leftover_materials.len() as u64,
                leftover_textures.len() as u64,
            );
            // Orden: sampler → texturas → depth → buffers → descriptor pool → pipeline → allocator → device.
            device.destroy_sampler(self.sampler, None);
            device.destroy_sampler(self.sampler_clamp, None);
            device.destroy_sampler(self.ibl_sampler, None);
            let material_sets: Vec<vk::DescriptorSet> = leftover_materials
                .iter()
                .map(|material| material.set)
                .collect();
            if !material_sets.is_empty() {
                // SAFETY: sets vivos, pool vivo, sin submits en vuelo.
                device
                    .free_descriptor_sets(self.descriptor_pool, &material_sets)
                    .expect("no se pudieron liberar los descriptor sets de materiales");
            }
            // Los UBO propios de cada material se liberan después de sus sets.
            for material in leftover_materials {
                if let Some(buffer) = material.material_ubo {
                    self.allocator
                        .destroy_buffer(buffer)
                        .expect("no se pudo liberar el UBO del material");
                }
            }
            // SAFETY: set vivo, pool propio vivo, sin submits en vuelo.
            device
                .free_descriptor_sets(self.composite_pool, &[self.composite_set])
                .expect("no se pudo liberar el descriptor set de composición");
            device.destroy_descriptor_pool(self.composite_pool, None);
            for texture in leftover_textures {
                destroy_texture(&self.ctx, &mut self.allocator, texture)
                    .expect("no se pudo liberar una textura");
            }
            for depth in self.depths.drain(..) {
                destroy_depth(&self.ctx, &mut self.allocator, depth)
                    .expect("no se pudo liberar el depth");
            }
            for slot in self.shadow_images.iter_mut() {
                for shadow in slot.drain(..).flatten() {
                    destroy_depth(&self.ctx, &mut self.allocator, shadow)
                        .expect("no se pudo liberar un mapa de sombras");
                }
            }
            for depth in self.offscreen_depths.drain(..) {
                destroy_depth(&self.ctx, &mut self.allocator, depth)
                    .expect("no se pudo liberar el depth offscreen");
            }
            if let Some(target) = self.offscreen.take() {
                device.destroy_image_view(target.view, None);
                device.destroy_image(target.image, None);
                self.allocator
                    .free_image(target.allocation)
                    .expect("no se pudo liberar la imagen offscreen");
            }
            for target in self.scene_hdr_targets.drain(..).flatten() {
                device.destroy_image_view(target.view, None);
                device.destroy_image(target.image, None);
                self.allocator
                    .free_image(target.allocation)
                    .expect("no se pudo liberar la imagen HDR");
            }
            for depth in self.picking_depths.drain(..) {
                destroy_depth(&self.ctx, &mut self.allocator, depth)
                    .expect("no se pudo liberar el depth de picking");
            }
            if let Some(target) = self.picking_target.take() {
                device.destroy_image_view(target.view, None);
                device.destroy_image(target.image, None);
                self.allocator
                    .free_image(target.allocation)
                    .expect("no se pudo liberar la imagen de picking");
            }
            if let Some(target) = self.composite_target.take() {
                device.destroy_image_view(target.view, None);
                device.destroy_image(target.image, None);
                self.allocator
                    .free_image(target.allocation)
                    .expect("no se pudo liberar la imagen de composición");
            }
            device.destroy_sampler(self.shadow_sampler, None);
            for buffer in self.uniform_buffers.drain(..) {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el UBO");
            }
            if let Some(buffer) = self.default_material_ubo.take() {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el UBO por defecto del material");
            }
            if let Some(buffer) = self.line_vertex_buffer.take() {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el line vertex buffer");
            }
            self.grid_pipeline.destroy(device);
            self.background_pipeline.destroy(device);
            self.line_pipeline.destroy(device);
            self.ui_pipeline.destroy(device);
            self.ui3d_pipeline.destroy(device);
            if let Some(texture) = self.ui_texture.take() {
                destroy_texture(&self.ctx, &mut self.allocator, texture)
                    .expect("no se pudo liberar el atlas de UI");
            }
            for buffer in self.ui_vertex_buffers.iter_mut().filter_map(Option::take) {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el vertex buffer de UI");
            }
            for buffer in self.ui3d_vertex_buffers.iter_mut().filter_map(Option::take) {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el vertex buffer de UI 3D");
            }
            if let Some(buffer) = self.ui3d_ubo.take() {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el UBO de UI 3D");
            }
            device.destroy_sampler(self.ui_sampler, None);
            device.destroy_descriptor_pool(self.ui_pool, None);
            self.picking_pipeline.destroy(device);
            self.picking_pipeline_flat.destroy(device);
            self.composite_pipeline.destroy(device);
            self.tonemap_pipeline.destroy(&self.ctx);
            unsafe {
                self.ctx
                    .device
                    .destroy_descriptor_pool(self.tonemap_pool, None);
                self.ctx.device.destroy_sampler(self.tonemap_sampler, None);
            }
            self.shadow_pipeline.destroy(device);
            for mesh in leftover_meshes {
                self.allocator
                    .destroy_buffer(mesh.index)
                    .expect("no se pudo liberar el index buffer");
                self.allocator
                    .destroy_buffer(mesh.vertex)
                    .expect("no se pudo liberar el vertex buffer");
            }
            // Log FINAL: después de destruir TODAS las asignaciones del allocator.
            self.log_resource_stats("cierre_final", 0, 0, 0);
            device.destroy_descriptor_pool(self.descriptor_pool, None);
            self.pipeline.destroy(device);
            for semaphore in &self.acquire_semaphores {
                device.destroy_semaphore(*semaphore, None);
            }
            for fence in &self.fences {
                device.destroy_fence(*fence, None);
            }
            device.destroy_command_pool(self.command_pool, None);
            if let Some(bundle) = &self.bundle {
                for semaphore in &bundle.render_finished {
                    device.destroy_semaphore(*semaphore, None);
                }
                for view in &bundle.views {
                    device.destroy_image_view(*view, None);
                }
                self.swapchain_loader.destroy_swapchain(bundle.handle, None);
            }
        }
        // `allocator` se suelta aquí, antes de que `Context` destruya el device.
    }
}

/// Sube vértices: staging HOST_VISIBLE → buffer VERTEX_BUFFER en GpuOnly.
fn upload_vertices(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    vertices: &[Vertex],
) -> Result<GpuBuffer> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(vertices));
    for vertex in vertices {
        for value in [
            vertex.position[0],
            vertex.position[1],
            vertex.position[2],
            vertex.normal[0],
            vertex.normal[1],
            vertex.normal[2],
            vertex.uv[0],
            vertex.uv[1],
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    upload(ctx, allocator, &bytes, vk::BufferUsageFlags::VERTEX_BUFFER)
}

/// Sube vértices de líneas (rejilla + gizmo) con staging.
fn upload_line_vertices(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    vertices: &[LineVertex],
) -> Result<GpuBuffer> {
    let bytes = line_vertices_bytes(vertices);
    upload(ctx, allocator, &bytes, vk::BufferUsageFlags::VERTEX_BUFFER)
}

/// Sube índices u16: staging → buffer INDEX_BUFFER en GpuOnly.
/// Sube índices u32 (formato del renderer).
fn upload_u32_indices(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    indices: &[u32],
) -> Result<GpuBuffer> {
    let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    upload(ctx, allocator, &bytes, vk::BufferUsageFlags::INDEX_BUFFER)
}

/// Sube vértices del renderer (pos+normal+uv, 32 B) desde bytes ya empaquetados.
fn upload_mesh_vertices(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    bytes: &[u8],
) -> Result<GpuBuffer> {
    upload(ctx, allocator, bytes, vk::BufferUsageFlags::VERTEX_BUFFER)
}

/// Copia genérica staging → buffer GpuOnly con barrera.
fn upload(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    bytes: &[u8],
    usage: vk::BufferUsageFlags,
) -> Result<GpuBuffer> {
    let mut staging = allocator.create_buffer(
        bytes.len() as u64,
        vk::BufferUsageFlags::TRANSFER_SRC,
        MemoryLocation::CpuToGpu,
    )?;
    allocator.write_bytes(&mut staging, bytes)?;
    let buffer = allocator.create_buffer(
        bytes.len() as u64,
        vk::BufferUsageFlags::TRANSFER_DST | usage,
        MemoryLocation::GpuOnly,
    )?;

    // SAFETY: buffers vivos, sin trabajo en vuelo; barrera TRANSFER→uso.
    unsafe {
        let pool_info =
            vk::CommandPoolCreateInfo::default().queue_family_index(ctx.queue_family_index);
        let pool = ctx.device.create_command_pool(&pool_info, None)?;
        let allocate = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = ctx.device.allocate_command_buffers(&allocate)?[0];
        ctx.device.begin_command_buffer(
            command_buffer,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;
        ctx.device.cmd_copy_buffer(
            command_buffer,
            staging.buffer,
            buffer.buffer,
            &[vk::BufferCopy::default().size(bytes.len() as u64)],
        );
        let dst_access = if usage.contains(vk::BufferUsageFlags::INDEX_BUFFER) {
            vk::AccessFlags2::INDEX_READ
        } else {
            vk::AccessFlags2::VERTEX_ATTRIBUTE_READ
        };
        let barrier = vk::BufferMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_INPUT)
            .dst_access_mask(dst_access)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(buffer.buffer)
            .offset(0)
            .size(vk::WHOLE_SIZE);
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().buffer_memory_barriers(slice::from_ref(&barrier)),
        );
        ctx.device.end_command_buffer(command_buffer)?;
        let fence = ctx
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)?;
        ctx.device.queue_submit(
            ctx.queue,
            slice::from_ref(
                &vk::SubmitInfo::default().command_buffers(slice::from_ref(&command_buffer)),
            ),
            fence,
        )?;
        ctx.device
            .wait_for_fences(slice::from_ref(&fence), true, u64::MAX)?;
        ctx.device.destroy_fence(fence, None);
        ctx.device.destroy_command_pool(pool, None);
    }
    allocator.destroy_buffer(staging)?;
    Ok(buffer)
}

/// Crea swapchain, imágenes, views y un semáforo por imagen.
fn create_bundle(
    ctx: &Context,
    loader: &swapchain::Device,
    width: u32,
    height: u32,
    old: vk::SwapchainKHR,
    no_vsync: bool,
) -> Result<Bundle> {
    // SAFETY: dispositivo físico y superficie válidos; consultas puras.
    let capabilities = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_capabilities(ctx.physical_device, ctx.surface)?
    };
    let formats = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_formats(ctx.physical_device, ctx.surface)?
    };
    let present_modes = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_present_modes(ctx.physical_device, ctx.surface)?
    };
    if formats.is_empty() || present_modes.is_empty() {
        return Err(RhiError::MissingRequirement(
            "la superficie no ofrece formatos o present modes".into(),
        ));
    }

    let preferred = vk::SurfaceFormatKHR {
        format: vk::Format::B8G8R8A8_SRGB,
        color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR,
    };
    let surface_format = if formats.contains(&preferred) {
        preferred
    } else {
        formats
            .iter()
            .find(|format| {
                format.format == vk::Format::R8G8B8A8_SRGB
                    || format.format == vk::Format::B8G8R8A8_UNORM
            })
            .copied()
            .unwrap_or(formats[0])
    };

    // Selección de present mode. Sin vsync (--no-vsync) se prioriza MAILBOX y
    // luego IMMEDIATE; si el driver no los ofrece, se avisa y se usa FIFO (D49).
    let present_mode = if no_vsync {
        if present_modes.contains(&vk::PresentModeKHR::MAILBOX) {
            gn_log::info!("present mode: MAILBOX (sin vsync)");
            vk::PresentModeKHR::MAILBOX
        } else if present_modes.contains(&vk::PresentModeKHR::IMMEDIATE) {
            gn_log::info!("present mode: IMMEDIATE (sin vsync)");
            vk::PresentModeKHR::IMMEDIATE
        } else {
            gn_log::warn!(
                "MAILBOX/IMMEDIATE no disponibles; se usa FIFO (vsync) aunque se pidió --no-vsync"
            );
            vk::PresentModeKHR::FIFO
        }
    } else if present_modes.contains(&vk::PresentModeKHR::FIFO) {
        vk::PresentModeKHR::FIFO
    } else {
        gn_log::warn!("FIFO no disponible; se usa {:?}", present_modes[0]);
        present_modes[0]
    };

    let mut image_count = capabilities.min_image_count + 1;
    if capabilities.max_image_count != 0 && image_count > capabilities.max_image_count {
        image_count = capabilities.max_image_count;
    }

    let (raw_width, raw_height) = if capabilities.current_extent.width == u32::MAX
        || capabilities.current_extent.height == u32::MAX
        || capabilities.current_extent.width == 0
        || capabilities.current_extent.height == 0
    {
        (width, height)
    } else {
        (
            capabilities.current_extent.width,
            capabilities.current_extent.height,
        )
    };
    let extent = vk::Extent2D {
        width: raw_width
            .clamp(
                capabilities.min_image_extent.width,
                capabilities.max_image_extent.width,
            )
            .max(1),
        height: raw_height
            .clamp(
                capabilities.min_image_extent.height,
                capabilities.max_image_extent.height,
            )
            .max(1),
    };

    let mut usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
    if capabilities
        .supported_usage_flags
        .contains(vk::ImageUsageFlags::TRANSFER_SRC)
    {
        usage |= vk::ImageUsageFlags::TRANSFER_SRC;
    }

    let create_info = vk::SwapchainCreateInfoKHR::default()
        .surface(ctx.surface)
        .min_image_count(image_count)
        .image_format(surface_format.format)
        .image_color_space(surface_format.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        .image_usage(usage)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .pre_transform(capabilities.current_transform)
        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
        .present_mode(present_mode)
        .clipped(true)
        .old_swapchain(old);

    // SAFETY: superficie, dispositivo y parámetros consultados; `old` vivo.
    let handle = unsafe { loader.create_swapchain(&create_info, None)? };
    let images = unsafe { loader.get_swapchain_images(handle)? };

    let mut views = Vec::with_capacity(images.len());
    let mut render_finished = Vec::with_capacity(images.len());
    let view_info = |image| {
        vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(surface_format.format)
            .components(vk::ComponentMapping::default())
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(1),
            )
    };
    let semaphore_info = vk::SemaphoreCreateInfo::default();

    for image in &images {
        // SAFETY: imágenes y formato del swapchain recién creado.
        unsafe {
            match ctx.device.create_image_view(&view_info(*image), None) {
                Ok(view) => views.push(view),
                Err(err) => {
                    loader.destroy_swapchain(handle, None);
                    for view in views {
                        ctx.device.destroy_image_view(view, None);
                    }
                    return Err(err.into());
                }
            }
            match ctx.device.create_semaphore(&semaphore_info, None) {
                Ok(semaphore) => render_finished.push(semaphore),
                Err(err) => {
                    for view in views {
                        ctx.device.destroy_image_view(view, None);
                    }
                    loader.destroy_swapchain(handle, None);
                    return Err(err.into());
                }
            }
        }
    }

    gn_log::info!(
        "swapchain: format={:?}, color_space={:?}, present={:?}, imágenes={}, extent={}x{}",
        surface_format.format,
        surface_format.color_space,
        present_mode,
        images.len(),
        extent.width,
        extent.height
    );

    Ok(Bundle {
        handle,
        format: surface_format.format,
        extent,
        images,
        views,
        render_finished,
    })
}

#[cfg(test)]
mod swapchain_tests {
    use super::should_recreate_swapchain;

    #[test]
    fn same_extent_no_recreate() {
        assert!(!should_recreate_swapchain((1280, 720), (1280, 720), false));
    }

    #[test]
    fn different_extent_recreates() {
        assert!(should_recreate_swapchain((1280, 720), (1422, 693), false));
    }

    #[test]
    fn out_of_date_or_suboptimal_forces() {
        assert!(should_recreate_swapchain((1280, 720), (1280, 720), true));
    }

    #[test]
    fn zero_extent_never_recreates() {
        assert!(!should_recreate_swapchain((1280, 720), (0, 0), true));
    }
}

/// Claves de caché de texturas (trasplante #2): color y dato con los mismos
/// bytes no deben compartir entrada ni formato.
#[cfg(test)]
mod texture_key_tests {
    use super::{DEFAULT_MR_PIXEL, linear_texture_key, texture_key};

    #[test]
    fn color_and_data_keys_differ_only_in_color_space() {
        let rgba = [128u8, 128, 255, 255];
        let color = texture_key(&rgba);
        let data = linear_texture_key(&rgba);
        assert_ne!(color, data, "color sRGB y dato UNORM no comparten clave");
        assert_eq!(color.hash, data.hash, "el hash de contenido es el mismo");
        assert!(color.srgb, "albedo se carga como sRGB");
        assert!(!data.srgb, "normal/MR/AO/emisiva se cargan como UNORM");
    }

    #[test]
    fn default_mr_pixel_is_rough_dielectric() {
        assert_eq!(DEFAULT_MR_PIXEL[2], 0, "B=metallic 0: dieléctrico");
        assert_eq!(DEFAULT_MR_PIXEL[1], 204, "G=roughness 0.8");
        assert_eq!(DEFAULT_MR_PIXEL, [0, 204, 0, 255]);
    }
}

#[cfg(test)]
mod offscreen_tests {
    use std::sync::Arc;

    use gn_core::Camera;
    use gn_math::{Mat4, Vec3};

    use super::{AlphaMode, DrawItem, LightData, LightKind, Renderer};
    use crate::{Context, TextureWrapMode, UiItem};

    fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        [
            rgba[index],
            rgba[index + 1],
            rgba[index + 2],
            rgba[index + 3],
        ]
    }

    /// D80: el viewport del editor dibuja sin ventana ni swapchain y lee la
    /// imagen de vuelta: esquina = fondo procedural del cielo (background.wgsl),
    /// centro = cubo tapándolo.
    #[test]
    fn offscreen_render_shows_cube_over_clear_color() {
        gn_log::init();
        gn_log::reset_validation_errors();
        // El `Arc` externo mantiene vivo el contexto hasta que el renderer
        // (declarado después, destruido antes) libera el allocator, igual
        // que en `gn-app`: si no, el device se destruye con memoria viva.
        let context = Arc::new(
            Context::new_headless().expect("no se pudo crear el contexto de Vulkan sin superficie"),
        );
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("no se pudo crear el renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let items = vec![DrawItem {
            mesh: renderer.cube_mesh(),
            material: renderer.default_material(),
            model: Mat4::IDENTITY,
        }];
        let image = renderer
            .render_offscreen(64, 64, &camera, &items)
            .expect("falló el render offscreen");
        assert_eq!((image.width, image.height), (64, 64));
        assert_eq!(image.rgba.len(), 64 * 64 * 4);

        // Esquina superior izquierda: cielo del gradiente procedural
        // (#4E79AB..#9AA0A2) en sRGB; ya no es el color de clear antiguo.
        let expected_background = [143, 153, 164, 255];
        let corner = pixel(&image.rgba, 64, 2, 2);
        for channel in 0..3 {
            assert!(
                corner[channel].abs_diff(expected_background[channel]) <= 2,
                "esquina={corner:?} esperaba ~= {expected_background:?}"
            );
        }
        assert!(
            image
                .rgba
                .iter()
                .skip(3)
                .step_by(4)
                .all(|alpha| *alpha == 255),
            "el readback offscreen fuerza alfa opaco (D82: la rejilla deja alfa 0)"
        );
        let center = pixel(&image.rgba, 64, 32, 32);
        let differs =
            (0..3).any(|channel| center[channel].abs_diff(expected_background[channel]) > 2);
        assert!(
            differs,
            "el centro debe ser el cubo y no el fondo: centro={center:?} fondo={expected_background:?}"
        );
        gn_log::assert_clean("test offscreen_render_shows_cube_over_clear_color");
    }

    /// Píxeles que una luz hace más brillantes que la escena sin luces (solo
    /// diferencias positivas: sin luz el shader devuelve el albedo entero).
    fn brighter_pixels(lit: &crate::CapturedImage, dark: &crate::CapturedImage) -> usize {
        lit.rgba
            .chunks(4)
            .zip(dark.rgba.chunks(4))
            .filter(|(lit, dark)| {
                (0..3).any(|channel| i32::from(lit[channel]) - i32::from(dark[channel]) > 20)
            })
            .count()
    }

    /// Cada tipo de luz ilumina el cubo desde arriba: punto, foco y área
    /// deben encender píxeles que la escena sin luces deja en albedo. Es la
    /// verificación del término de atenuación en el shader.
    #[test]
    fn every_light_kind_lights_the_cube() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let items = vec![DrawItem {
            mesh: renderer.cube_mesh(),
            material: renderer.default_material(),
            model: Mat4::from_scale(Vec3::splat(3.0)),
        }];
        renderer.set_lights(&[], 0.15);
        let dark = renderer
            .render_offscreen(64, 64, &camera, &items)
            .expect("render sin luces");
        for kind in [LightKind::Point, LightKind::Spot, LightKind::Area] {
            renderer.set_lights(
                &[LightData {
                    kind,
                    direction: [0.0, -1.0, 0.0],
                    position: [0.0, 3.0, 0.0],
                    color: [1.0, 1.0, 1.0],
                    intensity: 10.0,
                    range: 10.0,
                    inner_angle: 30.0,
                    outer_angle: 60.0,
                    size: 4.0,
                    casts_shadow: true,
                }],
                0.15,
            );
            let lit = renderer
                .render_offscreen(64, 64, &camera, &items)
                .expect("render con luz");
            let brighter = brighter_pixels(&lit, &dark);
            assert!(
                brighter > 20,
                "{kind:?} debe iluminar el cubo: {brighter} píxeles más claros"
            );
        }
        gn_log::assert_clean("test every_light_kind_lights_the_cube");
    }

    /// Punto, foco y área junto a una pared no iluminan el otro lado: su mapa
    /// de sombra se construye con el ojo en la posición de la luz. El punto
    /// del suelo al otro lado de la pared queda a oscuras con sombras (el
    /// `shadow_factor` del shader baja de 1), se enciende al apagarlas o al
    /// quitar la pared; el lado de la luz no se oscurece en el punto.
    #[test]
    fn point_spot_and_area_lights_are_blocked_by_a_wall() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let width = 128;
        let height = 128;
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer =
            Renderer::new_headless(context.clone(), width, height, false, false, false)
                .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 9.0, 3.0), 0.0, -1.2);
        let view_proj = gn_core::reverse_z_perspective(super::FOV_Y, 1.0, 0.1) * camera.view();
        let project = |point: Vec3| -> (u32, u32) {
            let clip = view_proj * point.extend(1.0);
            let ndc = clip.truncate() / clip.w;
            (
                ((ndc.x * 0.5 + 0.5) * width as f32).round() as u32,
                ((0.5 - ndc.y * 0.5) * height as f32).round() as u32,
            )
        };
        let left_point = Vec3::new(-2.0, 0.0, -0.5);
        let right_point = Vec3::new(2.0, 0.0, -0.5);
        let left_px = project(left_point);
        let right_px = project(right_point);
        let mesh = renderer.cube_mesh();
        let material = renderer.default_material();
        let floor = DrawItem {
            mesh: mesh.clone(),
            material: material.clone(),
            model: Mat4::from_translation(Vec3::new(0.0, -0.5, 0.0))
                * Mat4::from_scale(Vec3::new(10.0, 1.0, 10.0)),
        };
        let wall = DrawItem {
            mesh: mesh.clone(),
            material: material.clone(),
            model: Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0))
                * Mat4::from_scale(Vec3::new(0.2, 2.0, 6.0)),
        };
        let point_light = LightData {
            kind: LightKind::Point,
            position: [-2.5, 1.5, 0.0],
            color: [1.0, 1.0, 1.0],
            intensity: 200.0,
            range: 12.0,
            casts_shadow: true,
            ..LightData::default()
        };
        let spot_dir = (right_point - Vec3::from_array(point_light.position)).normalize();
        let spot_light = LightData {
            kind: LightKind::Spot,
            direction: spot_dir.to_array(),
            inner_angle: 35.0,
            outer_angle: 60.0,
            ..point_light
        };
        let area_light = LightData {
            kind: LightKind::Area,
            direction: spot_dir.to_array(),
            size: 1.0,
            ..point_light
        };
        let brightness = |rgba: &[u8], (x, y): (u32, u32)| -> u32 {
            let p = pixel(rgba, width, x, y);
            u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
        };
        for light in [point_light, spot_light, area_light] {
            renderer.set_lights(&[light], 0.0);
            renderer.set_shadows_enabled(true);
            let with_wall = renderer
                .render_offscreen(width, height, &camera, &[floor.clone(), wall.clone()])
                .expect("render con pared y sombras");
            renderer.set_shadows_enabled(false);
            let without_shadows = renderer
                .render_offscreen(width, height, &camera, &[floor.clone(), wall.clone()])
                .expect("render con pared sin sombras");
            renderer.set_shadows_enabled(true);
            let no_wall = renderer
                .render_offscreen(width, height, &camera, &[floor.clone()])
                .expect("render sin pared");

            let lit = brightness(&without_shadows.rgba, right_px);
            let shadowed = brightness(&with_wall.rgba, right_px);
            let clear = brightness(&no_wall.rgba, right_px);
            assert!(
                lit > 60,
                "{:?}: sin sombras el lado iluminado debe verse (brillo {lit})",
                light.kind
            );
            assert!(
                shadowed * 4 < lit,
                "{:?}: la pared debe bloquear la luz al otro lado (con sombra {shadowed}, sin sombra {lit})",
                light.kind
            );
            assert!(
                clear * 2 > lit,
                "{:?}: sin pared el punto debe iluminarse (sin pared {clear}, sin sombras {lit})",
                light.kind
            );
            if light.kind == LightKind::Point {
                let left_lit = brightness(&without_shadows.rgba, left_px);
                let left_shadowed = brightness(&with_wall.rgba, left_px);
                assert!(
                    left_lit > 60 && left_shadowed * 2 > left_lit,
                    "el lado de la luz no debe oscurecerse (con sombra {left_shadowed}, sin sombra {left_lit})"
                );
            }
        }
        gn_log::assert_clean("test point_spot_and_area_lights_are_blocked_by_a_wall");
    }

    /// D129: el pase 2D dibuja el quad de UI encima de la escena (blending
    /// alfa, sin profundidad) y un elemento invisible no deja rastro.
    #[test]
    fn ui_pass_draws_quads_over_the_scene() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        renderer.set_ui_items(&[UiItem {
            position: [32.0, 32.0],
            size: [32.0, 32.0],
            background_color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        }]);
        let image = renderer
            .render_offscreen(64, 64, &camera, &[])
            .expect("render con UI");
        assert_eq!(pixel(&image.rgba, 64, 32, 32), [255, 0, 0, 255]);
        assert_ne!(
            pixel(&image.rgba, 64, 2, 2),
            [255, 0, 0, 255],
            "fuera del quad queda el clear"
        );

        // Invisible: no se dibuja nada.
        renderer.set_ui_items(&[UiItem {
            visible: false,
            ..Default::default()
        }]);
        let image = renderer
            .render_offscreen(64, 64, &camera, &[])
            .expect("render sin UI");
        assert_ne!(pixel(&image.rgba, 64, 32, 32), [255, 0, 0, 255]);
        gn_log::assert_clean("test ui_pass_draws_quads_over_the_scene");
    }

    /// D134 (5c.4b): la UI diegética se dibuja en el pase 3D con su UBO
    /// `view_proj` y test de profundidad activo: un quad delante del cubo se
    /// ve; uno detrás queda oculto donde el cubo escribe profundidad.
    #[test]
    fn ui3d_pass_draws_depth_tested_quads() {
        use crate::Ui3dVertex;

        fn quad(center: [f32; 3], half: [f32; 2], color: [f32; 4]) -> Vec<Ui3dVertex> {
            let vertex = |sx: f32, sy: f32| Ui3dVertex {
                position: [
                    center[0] + sx * half[0],
                    center[1] + sy * half[1],
                    center[2],
                ],
                uv: [0.0, 0.0],
                color,
                border_color: [0.0; 4],
                local: [sx * half[0], sy * half[1]],
                half_size: half,
                corner_radius: 0.0,
                border_width: 0.0,
                mode: 0.0,
            };
            let (bl, br, tr, tl) = (
                vertex(-1.0, -1.0),
                vertex(1.0, -1.0),
                vertex(1.0, 1.0),
                vertex(-1.0, 1.0),
            );
            vec![bl, br, tr, bl, tr, tl]
        }

        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let items = vec![DrawItem {
            mesh: renderer.cube_mesh(),
            material: renderer.default_material(),
            model: Mat4::IDENTITY,
        }];
        let red = [1.0, 0.0, 0.0, 1.0];

        // Quad delante del cubo (z=1): tapa al cubo en el centro.
        renderer.set_ui3d_vertices(quad([0.0, 0.45, 1.0], [1.0, 1.0], red));
        let front = renderer
            .render_offscreen(64, 64, &camera, &items)
            .expect("render con UI diegética delante");
        assert_eq!(
            pixel(&front.rgba, 64, 32, 32),
            [255, 0, 0, 255],
            "el quad diegético delante del cubo se ve en el centro"
        );

        // Referencia sin UI: el centro es el cubo y fuera de él queda el fondo.
        renderer.set_ui3d_vertices(Vec::new());
        let reference = renderer
            .render_offscreen(64, 64, &camera, &items)
            .expect("render sin UI diegética");

        // Quad detrás del cubo (z=-1): el depth del cubo lo ocluye donde tapa,
        // pero fuera de la silueta del cubo sí se dibuja.
        renderer.set_ui3d_vertices(quad([0.0, -0.16, -1.0], [2.0, 2.0], red));
        let behind = renderer
            .render_offscreen(64, 64, &camera, &items)
            .expect("render con UI diegética detrás");
        assert_eq!(
            pixel(&behind.rgba, 64, 32, 32),
            pixel(&reference.rgba, 64, 32, 32),
            "el cubo ocluye el quad diegético que está detrás"
        );
        assert_eq!(
            pixel(&behind.rgba, 64, 23, 32),
            [255, 0, 0, 255],
            "fuera del cubo el quad de detrás sí se dibuja"
        );
        gn_log::assert_clean("test ui3d_pass_draws_depth_tested_quads");
    }

    /// Tamaño 0 y swapchain sobre un renderer sin superficie: errores claros.
    #[test]
    fn offscreen_rejects_zero_size_and_swapchain_path() {
        gn_log::init();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let err = renderer
            .render_offscreen(0, 64, &camera, &[])
            .err()
            .expect("0 de ancho debe fallar");
        assert!(
            err.to_string().contains("tamaño 0x64"),
            "error sin diagnóstico: {err}"
        );
        let err = renderer
            .render(64, 64, true, &camera, &[], false)
            .err()
            .expect("render de swapchain sin bundle debe fallar");
        assert!(
            err.to_string().contains("render_offscreen"),
            "error sin diagnóstico: {err}"
        );
    }

    /// D84: el pass de picking pinta el color plano exacto del ítem en el
    /// centro (UNORM, sin conversión sRGB) y negro fuera.
    #[test]
    fn picking_paints_exact_id_color_at_center() {
        use super::{DrawItem, PickItem};

        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let items = vec![PickItem {
            item: DrawItem {
                mesh: renderer.cube_mesh(),
                material: renderer.default_material(),
                model: Mat4::IDENTITY,
            },
            id: [10, 20, 30],
        }];
        let image = renderer
            .render_picking(64, 64, &camera, &items)
            .expect("falló el render de picking");
        assert_eq!(pixel(&image.rgba, 64, 32, 32), [10, 20, 30, 255]);
        assert_eq!(pixel(&image.rgba, 64, 2, 2), [0, 0, 0, 255]);
        gn_log::assert_clean("test picking_paints_exact_id_color_at_center");
    }

    /// Trasplante #3: un material `Blend` se mezcla sobre el objeto opaco de
    /// detrás con `SRC_ALPHA`/`ONE_MINUS_SRC_ALPHA` en espacio lineal.
    #[test]
    fn alpha_blend_mixes_transparent_over_opaque() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        // Sin rejilla ni ejes: el tinte y el eje Z taparían la medida de color.
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, true, true)
            .expect("renderer sin swapchain");
        renderer.set_pbr_enabled(false);
        renderer.set_lights(&[], 0.0);
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let cube = renderer.cube_mesh();
        let green = renderer
            .upload_material(
                [0.0, 1.0, 0.0, 1.0],
                None,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material verde");
        let red_half = renderer
            .upload_material_with_alpha(
                [1.0, 0.0, 0.0, 0.5],
                None,
                AlphaMode::Blend,
                0.5,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material transparente");
        // Quad de una sola cara en XY (frente al fondo) para que la mezcla
        // sea exactamente una capa; el cubo con cull NONE mezclaría sus dos
        // caras y el resultado sería 0.75/0.25 en vez de 0.5/0.5.
        let quad = renderer
            .upload_mesh(
                &[
                    [-2.0, -2.0, 0.0],
                    [2.0, -2.0, 0.0],
                    [2.0, 2.0, 0.0],
                    [-2.0, 2.0, 0.0],
                ],
                &[[0.0, 0.0, 1.0]; 4],
                &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                &[0, 1, 2, 0, 2, 3],
            )
            .expect("quad del cristal");
        let backdrop = DrawItem {
            mesh: cube,
            material: green,
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0))
                * Mat4::from_scale(Vec3::splat(4.0)),
        };
        let glass = DrawItem {
            mesh: quad,
            material: red_half,
            model: Mat4::from_translation(Vec3::new(0.0, 0.45, 1.0)),
        };
        let opaque_only = renderer
            .render_offscreen(64, 64, &camera, &[backdrop.clone()])
            .expect("render del fondo opaco");
        let blended = renderer
            .render_offscreen(64, 64, &camera, &[backdrop, glass])
            .expect("render con cristal");
        let background = pixel(&opaque_only.rgba, 64, 32, 32);
        let mixed = pixel(&blended.rgba, 64, 32, 32);
        assert!(
            background[1] > 240 && background[0] < 10 && background[2] < 10,
            "el fondo opaco debe ser verde puro: {background:?}"
        );
        // Mezcla en lineal (framebuffer sRGB): 0.5*rojo + 0.5*verde =
        // (0.5, 0.5, 0) -> sRGB ~188 en R y G, B ~0.
        assert!(
            (i32::from(mixed[0]) - 188).abs() <= 6
                && (i32::from(mixed[1]) - 188).abs() <= 6
                && mixed[2] < 10,
            "mezcla alfa esperada ~(188,188,0), obtenida {mixed:?}"
        );
        gn_log::assert_clean("test alpha_blend_mixes_transparent_over_opaque");
    }

    /// Trasplante #3: `Mask` descarta los píxeles con alfa bajo el corte
    /// (revelando el fondo) y conserva los que lo superan.
    #[test]
    fn alpha_mask_discards_below_cutoff_and_reveals_backdrop() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        // Sin rejilla ni ejes: el tinte y el eje Z taparían la medida de color.
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, true, true)
            .expect("renderer sin swapchain");
        renderer.set_pbr_enabled(false);
        renderer.set_lights(&[], 0.0);
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let cube = renderer.cube_mesh();
        let green = renderer
            .upload_material(
                [0.0, 1.0, 0.0, 1.0],
                None,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material verde");
        let discarded = renderer
            .upload_material_with_alpha(
                [1.0, 0.0, 0.0, 0.2],
                None,
                AlphaMode::Mask,
                0.5,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material máscara descartado");
        let kept = renderer
            .upload_material_with_alpha(
                [1.0, 0.0, 0.0, 0.8],
                None,
                AlphaMode::Mask,
                0.5,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material máscara conservado");
        let backdrop = DrawItem {
            mesh: cube.clone(),
            material: green,
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0))
                * Mat4::from_scale(Vec3::splat(4.0)),
        };
        let mask_item = |material| DrawItem {
            mesh: cube.clone(),
            material,
            model: Mat4::IDENTITY,
        };
        let backdrop_only = renderer
            .render_offscreen(64, 64, &camera, &[backdrop.clone()])
            .expect("render del fondo");
        let with_discard = renderer
            .render_offscreen(64, 64, &camera, &[backdrop.clone(), mask_item(discarded)])
            .expect("render con máscara descartada");
        let with_kept = renderer
            .render_offscreen(64, 64, &camera, &[backdrop, mask_item(kept)])
            .expect("render con máscara conservada");
        let reference = pixel(&backdrop_only.rgba, 64, 32, 32);
        let revealed = pixel(&with_discard.rgba, 64, 32, 32);
        let visible = pixel(&with_kept.rgba, 64, 32, 32);
        assert!(
            reference[1] > 240 && reference[0] < 10,
            "el fondo de referencia debe ser verde: {reference:?}"
        );
        assert_eq!(
            revealed, reference,
            "el alfa 0.2 < 0.5 debe descartarse y revelar el fondo"
        );
        assert!(
            visible[0] > 240 && visible[1] < 10 && visible[2] < 10,
            "el alfa 0.8 >= 0.5 debe dibujarse opaco en rojo: {visible:?}"
        );
        gn_log::assert_clean("test alpha_mask_discards_below_cutoff_and_reveals_backdrop");
    }

    /// Trasplante #3: un objeto `Blend` interpuesto entre la luz y el suelo
    /// no proyecta sombra; el mismo objeto opaco sí la proyecta.
    #[test]
    fn blend_object_between_light_and_floor_casts_no_shadow() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let width = 128;
        let height = 128;
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        // Sin rejilla ni ejes: el tinte de la rejilla alteraría el brillo del receptor.
        let mut renderer =
            Renderer::new_headless(context.clone(), width, height, false, true, true)
                .expect("renderer sin swapchain");
        renderer.set_pbr_enabled(false);
        renderer.set_lights(
            &[LightData {
                direction: [0.5, -1.0, 0.5],
                color: [1.0, 1.0, 1.0],
                intensity: 0.5,
                casts_shadow: true,
                ..LightData::default()
            }],
            0.0,
        );
        renderer.set_shadows_enabled(true);
        let camera = Camera::new(Vec3::new(0.0, 9.0, 3.0), 0.0, -1.2);
        let view_proj = gn_core::reverse_z_perspective(super::FOV_Y, 1.0, 0.1) * camera.view();
        let project = |point: Vec3| -> (u32, u32) {
            let clip = view_proj * point.extend(1.0);
            let ndc = clip.truncate() / clip.w;
            (
                ((ndc.x * 0.5 + 0.5) * width as f32).round() as u32,
                ((0.5 - ndc.y * 0.5) * height as f32).round() as u32,
            )
        };
        let (px, py) = project(Vec3::new(0.5, 0.0, 0.5));
        let cube = renderer.cube_mesh();
        let floor_material = renderer
            .upload_material(
                [0.8, 0.8, 0.8, 1.0],
                None,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material del suelo");
        let opaque_material = renderer
            .upload_material(
                [1.0, 0.0, 0.0, 1.0],
                None,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material opaco");
        let blend_material = renderer
            .upload_material_with_alpha(
                [1.0, 0.0, 0.0, 0.5],
                None,
                AlphaMode::Blend,
                0.5,
                TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
            )
            .expect("material de vidrio");
        let floor = DrawItem {
            mesh: cube.clone(),
            material: floor_material,
            model: Mat4::from_translation(Vec3::new(0.0, -0.5, 0.0))
                * Mat4::from_scale(Vec3::new(10.0, 1.0, 10.0)),
        };
        let blocker = |material| DrawItem {
            mesh: cube.clone(),
            material,
            model: Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0)),
        };
        let brightness = |image: &crate::CapturedImage| -> u32 {
            let p = pixel(&image.rgba, width, px, py);
            u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
        };

        let blend_shadow_on = renderer
            .render_offscreen(
                width,
                height,
                &camera,
                &[floor.clone(), blocker(blend_material.clone())],
            )
            .expect("render con vidrio y sombras");
        renderer.set_shadows_enabled(false);
        let blend_shadow_off = renderer
            .render_offscreen(
                width,
                height,
                &camera,
                &[floor.clone(), blocker(blend_material)],
            )
            .expect("render con vidrio sin sombras");
        renderer.set_shadows_enabled(true);
        let lit = brightness(&blend_shadow_on);
        let unshadowed = brightness(&blend_shadow_off);
        assert!(
            lit > 300,
            "el suelo debe estar iluminado en el receptor: brillo {lit}"
        );
        assert!(
            lit.abs_diff(unshadowed) <= 3,
            "el vidrio Blend no debe proyectar sombra: con sombra {lit}, sin sombra {unshadowed}"
        );

        let opaque_shadow_on = renderer
            .render_offscreen(
                width,
                height,
                &camera,
                &[floor.clone(), blocker(opaque_material.clone())],
            )
            .expect("render con bloqueador opaco y sombras");
        renderer.set_shadows_enabled(false);
        let opaque_shadow_off = renderer
            .render_offscreen(width, height, &camera, &[floor, blocker(opaque_material)])
            .expect("render con bloqueador opaco sin sombras");
        let shadowed = brightness(&opaque_shadow_on);
        let control_lit = brightness(&opaque_shadow_off);
        assert!(
            shadowed * 4 < control_lit,
            "el bloqueador opaco debe sombrear el receptor: con sombra {shadowed}, sin sombra {control_lit}"
        );
        gn_log::assert_clean("test blend_object_between_light_and_floor_casts_no_shadow");
    }

    /// 4e revisión (caché 4c.6 parcial + mapas bajo demanda): con dos
    /// luces con sombra, mover solo la cámara NO repite pases (tras
    /// grabar ambos frames en vuelo); mover el objeto, mover una luz
    /// o cambiar la lista sí invalida y regraba, nunca deja sombra
    /// vieja. Los mapas nacen bajo demanda: 2 al crear (slot 0) y 4
    /// tras usar dos slots.
    #[test]
    fn shadow_cache_reuses_maps_until_inputs_change() {
        use super::LightData;

        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        assert_eq!(
            renderer.allocated_shadow_maps(),
            2,
            "al arrancar solo existen los 2 mapas del slot 0 (128 MiB)"
        );
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let moved_camera = Camera::new(Vec3::new(0.8, 2.0, 6.0), 0.1, -0.3);
        let cube_mesh = renderer.cube_mesh();
        let cube_material = renderer.default_material();
        let item = |x: f32| {
            vec![DrawItem {
                mesh: cube_mesh.clone(),
                material: cube_material.clone(),
                model: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            }]
        };
        let luz = |direction: [f32; 3], casts_shadow: bool| LightData {
            direction,
            color: [1.0, 1.0, 1.0],
            intensity: 0.85,
            casts_shadow,
            ..LightData::default()
        };
        renderer.set_lights(
            &[luz([0.4, -1.0, 0.3], true), luz([-0.8, -0.5, -0.6], true)],
            0.15,
        );
        assert_eq!(
            renderer.allocated_shadow_maps(),
            2,
            "fijar las luces no crea mapas: nacen al primer render que los usa"
        );

        let render = |renderer: &mut Renderer, camera: &Camera, items: &[DrawItem]| {
            renderer
                .render_offscreen(64, 64, camera, items)
                .expect("render offscreen de la caché")
        };
        // Frame 0 y frame 1 graban sus dos slots; el tercero (cámara
        // movida, misma escena) ya no repite ningún pase.
        let _ = render(&mut renderer, &camera, &item(0.0));
        assert_eq!(renderer.shadow_passes_recorded(), 2, "frame 0: dos pases");
        assert_eq!(
            renderer.allocated_shadow_maps(),
            4,
            "dos slots en uso: 4 mapas (256 MiB)"
        );
        let _ = render(&mut renderer, &camera, &item(0.0));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            4,
            "frame 1: su imagen estaba virgen, regraba los dos slots"
        );
        let _ = render(&mut renderer, &moved_camera, &item(0.0));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            4,
            "solo cambia la cámara: la caché reutiliza ambos mapas"
        );
        // Mover el objeto invalida los dos frames por turno.
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            6,
            "objeto movido: regraba"
        );
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            8,
            "el otro frame en vuelo también estaba viejo"
        );
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(renderer.shadow_passes_recorded(), 8, "estable otra vez");
        // Cambiar la dirección de la segunda luz invalida igual.
        renderer.set_lights(
            &[luz([0.4, -1.0, 0.3], true), luz([0.9, -1.0, 0.2], true)],
            0.15,
        );
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            9,
            "girada solo la extra: regraba su slot; el 0 se reutiliza"
        );
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(renderer.shadow_passes_recorded(), 10, "y su frame gemelo");
        // Desmarcar la segunda: el slot 0 conserva su huella y no
        // regraba; el slot 1 deja de muestrearse (sin pase).
        renderer.set_lights(&[luz([0.4, -1.0, 0.3], true)], 0.15);
        let _ = render(&mut renderer, &moved_camera, &item(0.5));
        assert_eq!(
            renderer.shadow_passes_recorded(),
            10,
            "desmarcar no invalida el mapa del slot 0 ni regraba el 1"
        );
        assert_eq!(
            renderer.allocated_shadow_maps(),
            4,
            "los mapas ya creados se conservan hasta el cierre"
        );
        gn_log::assert_clean("test shadow_cache_reuses_maps_until_inputs_change");
    }
}

/// 4e revisión (D105): reglas de la lista de luces — recorte a 8,
/// slots de sombra hasta 4 y aviso único — con y sin GPU.
#[cfg(test)]
mod multi_light_tests {
    use std::sync::Arc;

    use gn_core::store::{Handle, MaterialTag, MeshTag};
    use gn_math::{Mat4, Vec3};

    use super::{
        Aabb, DrawItem, LightData, LightKind, MAX_LIGHTS, Renderer, prepare_lights,
        shadow_fingerprint, shadow_slots,
    };
    use crate::Context;

    fn light(intensity: f32, casts_shadow: bool) -> LightData {
        LightData {
            direction: [0.4, -1.0, 0.3],
            color: [1.0, 1.0, 1.0],
            intensity,
            casts_shadow,
            ..LightData::default()
        }
    }

    /// Cada luz marcada recibe SU slot en orden (dos marcadas, dos
    /// sombras); ninguna marcada, ningún slot.
    #[test]
    fn each_marked_light_gets_its_own_shadow_slot_in_order() {
        assert_eq!(shadow_slots(&[]), (Vec::new(), false));
        assert_eq!(
            shadow_slots(&[light(0.85, false), light(0.5, false)]),
            (vec![-1, -1], false),
            "ninguna marcada: sin sombra (regla D105)"
        );
        assert_eq!(
            shadow_slots(&[light(0.85, true), light(0.5, true)]),
            (vec![0, 1], false),
            "dos marcadas: dos slots, dos sombras"
        );
        assert_eq!(
            shadow_slots(&[light(0.85, false), light(0.5, true), light(0.2, true)]),
            (vec![-1, 0, 1], false),
            "las no marcadas no consumen slot"
        );
    }

    /// Tope de 4 con sombra: la quinta marcada ilumina sin sombra y
    /// se reporta el exceso; exactamente 4 no desborda.
    #[test]
    fn shadow_slots_cap_at_four_marked_lights() {
        let six: Vec<LightData> = (0..6).map(|i| light(i as f32, true)).collect();
        assert_eq!(
            shadow_slots(&six),
            (vec![0, 1, 2, 3, -1, -1], true),
            "solo proyectan las 4 primeras marcadas"
        );
        let four: Vec<LightData> = (0..4).map(|i| light(i as f32, true)).collect();
        assert_eq!(shadow_slots(&four), (vec![0, 1, 2, 3], false));
    }

    /// Las direccionales, focos (spot), puntos y áreas con casts_shadow
    /// reciben slot en orden.
    #[test]
    fn shadow_slots_for_directional_spot_point_and_area_lights() {
        let punctual = LightData {
            kind: LightKind::Point,
            casts_shadow: true,
            ..LightData::default()
        };
        let spot = LightData {
            kind: LightKind::Spot,
            casts_shadow: true,
            ..LightData::default()
        };
        assert_eq!(
            shadow_slots(&[punctual, light(0.5, true), spot]),
            (vec![0, 1, 2], false),
            "punto, direccional y foco marcados reciben slots en orden"
        );
        let area = LightData {
            kind: LightKind::Area,
            casts_shadow: true,
            ..LightData::default()
        };
        assert_eq!(
            shadow_slots(&[area]),
            (vec![0], false),
            "el área marcada también proyecta sombra"
        );
        let unmarked_spot = LightData {
            kind: LightKind::Spot,
            casts_shadow: false,
            ..LightData::default()
        };
        let unmarked_area = LightData {
            kind: LightKind::Area,
            casts_shadow: false,
            ..LightData::default()
        };
        assert_eq!(
            shadow_slots(&[unmarked_spot, unmarked_area]),
            (vec![-1, -1], false),
            "foco y área sin marca no consumen slot"
        );
        assert_eq!(
            shadow_slots(&[spot, area]),
            (vec![0, 1], false),
            "foco y área marcados reciben slots consecutivos"
        );
    }

    #[test]
    fn prepare_lights_truncates_to_eight_and_reports_overflow() {
        let many: Vec<LightData> = (0..12).map(|i| light(i as f32, i == 11)).collect();
        let (used, overflow) = prepare_lights(&many);
        assert!(overflow, "12 luces desborda el máximo de 8");
        assert_eq!(used.len(), MAX_LIGHTS);
        assert_eq!(used[7].intensity, 7.0, "se quedan las 8 primeras");
        assert_eq!(
            shadow_slots(&used),
            (vec![-1; MAX_LIGHTS], false),
            "la única marcada era la 12: fuera del recorte no sombrea"
        );

        let (used, overflow) = prepare_lights(&many[..3]);
        assert!(!overflow);
        assert_eq!(used.len(), 3);

        let (used, overflow) = prepare_lights(&[]);
        assert!(
            !overflow && used.is_empty(),
            "sin luces: lista vacía, sin aviso"
        );
    }

    /// Con una luz el resultado es el de siempre (D105): el corte a
    /// 8 y el slot 0 conservan el caso histórico.
    #[test]
    fn single_light_prepares_to_itself() {
        let one = [light(0.85, true)];
        let (used, overflow) = prepare_lights(&one);
        assert!(!overflow);
        assert_eq!(used, one.to_vec());
        assert_eq!(shadow_slots(&used), (vec![0], false));
    }

    /// El aviso de exceso de sombras sale una vez por racha:
    /// `set_lights` devuelve si esta llamada avisó, y una lista sin
    /// exceso rearme la guarda para la siguiente racha.
    #[test]
    fn set_lights_warns_once_per_shadow_overflow_streak() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
        // Clon guardado fuera, como en el resto de tests GPU: el
        // dispositivo debe caer después de que el renderer suelte su
        // allocator, no al caer el campo `context` del renderer.
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)
            .expect("renderer sin swapchain");
        let marked =
            |count: usize| -> Vec<LightData> { (0..count).map(|_| light(0.85, true)).collect() };
        assert!(
            renderer.set_lights(&marked(6), 0.15),
            "la primera llamada con 6 marcadas avisa"
        );
        assert!(
            !renderer.set_lights(&marked(6), 0.15),
            "a mitad de la racha no repite el aviso"
        );
        assert!(
            !renderer.set_lights(&marked(4), 0.15),
            "sin exceso no hay aviso (y rearme la guarda)"
        );
        assert!(
            renderer.set_lights(&marked(5), 0.15),
            "una racha nueva vuelve a avisar"
        );
        gn_log::assert_clean("test set_lights_warns_once_per_shadow_overflow_streak");
    }

    /// La huella de la caché solo cambia con lo que cambia el
    /// contenido del mapa: matriz de la luz, caja de la escena e
    /// ítems que proyectan (malla, validez, matriz de modelo).
    #[test]
    fn shadow_fingerprint_changes_only_with_map_inputs() {
        let bounds = Aabb {
            min: Vec3::ZERO,
            max: Vec3::ONE,
        };
        let dir = Vec3::new(0.4, -1.0, 0.3);
        let matrix = gn_math::light_view_proj(dir, (bounds.min, bounds.max));
        let other_matrix =
            gn_math::light_view_proj(Vec3::new(-0.4, -1.0, 0.3), (bounds.min, bounds.max));
        let item = |mesh_index: u32, x: f32| DrawItem {
            mesh: Handle::<MeshTag>::stale(mesh_index, 0),
            material: Handle::<MaterialTag>::stale(0, 0),
            model: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        };
        let items = vec![item(1, 0.0)];
        let valid = [(true, false)];
        let flags = [1u8];
        let base = shadow_fingerprint(&items, &valid, Some(&bounds), matrix, &flags);
        assert_eq!(
            shadow_fingerprint(&items, &valid, Some(&bounds), matrix, &flags),
            base,
            "mismos insumos, misma huella (reutilizar)"
        );
        assert_ne!(
            shadow_fingerprint(&[item(1, 0.5)], &valid, Some(&bounds), matrix, &flags),
            base,
            "mover un objeto que proyecta cambia la huella"
        );
        assert_ne!(
            shadow_fingerprint(&items, &valid, Some(&bounds), other_matrix, &flags),
            base,
            "cambiar la dirección de la luz cambia la huella"
        );
        assert_ne!(
            shadow_fingerprint(&[item(2, 0.0)], &valid, Some(&bounds), matrix, &flags),
            base,
            "cambiar la malla proyectada cambia la huella"
        );
        assert_ne!(
            shadow_fingerprint(&items, &[(false, false)], Some(&bounds), matrix, &flags),
            base,
            "perder la validez de la malla cambia la huella"
        );
        assert_ne!(
            shadow_fingerprint(&items, &valid, None, matrix, &flags),
            base,
            "quitar la caja de la escena cambia la huella"
        );
        assert_ne!(
            shadow_fingerprint(&items, &valid, Some(&bounds), matrix, &[0u8]),
            base,
            "pasar un objeto a Blend (sin sombra) cambia la huella"
        );
    }
}
