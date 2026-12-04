# Decisiones técnicas

Cada decisión lleva su motivo. Si una decisión cambia, se añade una entrada nueva
indicando qué la reemplaza; no se borra el histórico.

| # | Decisión | Motivo | Alternativa descartada |
|---|---|---|---|
| D01 | Rust, edition 2024 | Seguridad de memoria y rendimiento sin GC; el usuario eligió Rust. | C++ (complejidad de CMake), C# (dependencia de Microsoft), Zig (poco conocido por el equipo). |
| D02 | Workspace Cargo con crates `gn-*` | Permite crecer por módulos y mantener `unsafe` aislado. | Crate único: se vuelve ingobernable al añadir editor, física, etc. |
| D03 | Matemáticas con `glam`, reexportadas por `gn-math` | Petición del director. `glam` está probado, es rápido y usa SIMD; evita bugs sutiles en matrices/cuaterniones. | Escribir vectores/matrices propios. |
| D04 | ECS **pospuesto** a la fase de escena | Decidir el modelo de ECS sin saber cómo se estructuran renderer y editor es prematuro. | Elegir archetype/ECS bitmap ahora. |
| D05 | Vulkan 1.3 mediante `ash` | API explícita, multiplataforma real (Windows/Linux/macOS vía MoltenVK), y control total del render graph. | OpenGL (menos control), wgpu (abstracción que queremos construir nosotros), DirectX 12 (solo Windows). |
| D06 | `ash` con carga dinámica (`loaded`) | No hace falta instalar el Vulkan SDK para compilar; se usa el loader del sistema en runtime. Reduce fricción en PC del director y en CI. | Enlazar contra `vulkan-1.lib` del SDK. |
| D07 | Validation layers obligatorias en debug | Un error de validación es un bug del motor, no un aviso. `gn-log::assert_clean` hace fallar el proceso si aparece uno. | Ignorar mensajes del validation layer. |
| D08 | Shaders en WGSL compilados a SPIR-V con `naga` | `naga` es Rust puro: no depende de compiladores nativos en build time y mantiene un solo lenguaje de shaders. WGSL es el mismo lenguaje que WebGPU, útil si luego exportamos a web. | GLSL + glslangShaderC (nativo), HLSL + DXC (nativo), SPIR-V a mano. |
| D09 | `winit` 0.30 para ventana/input | Estándar de facto y suficiente para ventanas multiplataforma; expone `raw-window-handle` para Vulkan. | SDL2 / GLFW (nativos). |
| D10 | Editor con `egui` + backend Vulkan propio | `egui` es Rust puro y encaja con nuestro renderer. Un backend propio evita mezclar wgpu con Vulkan y evita dependencias C++ de dear-imgui. | dear-imgui-sys (requiere compilador C++), egui-wgpu (segunda API gráfica). |
| D11 | Logging con `tracing` envuelto en `gn-log` | Un único punto para filtros (`RUST_LOG`), archivo de log y contador de errores de validación. | `println!` / `dbg!`. |
| D12 | Hitos 0a / 0b / 0c y commit por subhito | Cada subhito se verifica y se reporta antes de seguir; el director mantiene el control. | Un único commit grande al final. |
| D13 | Modo captura `--screenshot out.png --frames N` | Necesario para que el director revise el resultado sin depender de una ventana interactiva. | Revisión visual manual. |
| D14 | Sin `vk_mem_alloc` (por ahora) | En 0b/0c bastan asignaciones dedicadas; se revisará al llegar a recursos y render graph. | Introducir VMA desde el primer día. |
| D15 | Exportación: Windows → Linux/macOS → móvil | Orden definido por el director; el editor corre siempre en PC. | Multihilo simultáneo desde el inicio. |
| D16 | **Resuelto: toolchain MSVC** | El director cambió a `x86_64-pc-windows-msvc` e instaló Visual Studio 2026 con las herramientas C++. Se eliminaron `tools/bin/`, `.cargo/config.toml` y `docs/BINARIOS.md`, y se reescribió el commit del 0a para que ningún binario GPL quede en el historial. | Solución temporal anterior: `as.exe`/`dlltool.exe` de MinGW + `-C dlltool=` (descartada). |
| D17 | Requisitos de selección de dispositivo en 0b | El director los pidió explícitamente: GPU dedicada > integrada, detectar memoria unificada, verificar features antes de usarlas y registrar GPU/driver en el log. Evita elegir la GPU integrada en portátiles. | Elegir el primer dispositivo que tenga cola de gráficos. |
| D18 | Bucle limitado en 0b | `ControlFlow::Poll` + `request_redraw()` en cada iteración quema CPU y produce cientos de miles de frames. En 0b-1 se cambia a `ControlFlow::Wait` (aún no hay swapchain). En 0b-2 se revisará el ritmo FIFO/vsync. | Bucle libre del 0a (solo válido mientras no hay render). |
| D19 | Requisitos de resize del 0b-2 | **a)** Implementado: se ignoran resizes con el mismo tamaño y se suspende el render con `0x0`/oclusión; `device_wait_idle` + `old_swapchain` y destrucción del handle anterior. **b)** Sigue pendiente para cuando se necesite memoria: decidir y documentar el allocator (`gpu-allocator` u otro) antes de implementarlo. | Recrear el swapchain en cada evento de resize; elegir el allocator sobre la marcha. |
| D20 | Superficie con `ash-window` | Usa `raw-window-handle` de `winit`, así que la misma creación sirve para Win32, X11 y Wayland sin código nativo propio. Documentado aquí porque el director lo pidió. | Escribir `VkWin32SurfaceCreateInfoKHR` a mano (no portable). |
| D21 | Validación de sincronización en debug | Se activa `VK_EXT_validation_features` con `SYNCHRONIZATION_VALIDATION` cuando está disponible; detecta usos incorrectos de barreras/semáforos. Es sencillo y refuerza D07. | No activarla y fiarse solo de la validación general. |
| D19b | **Allocator: `gpu-allocator` envuelto en `gn-rhi::allocator`** | El director lo recomendó. Proporciona `create_buffer` / `destroy_buffer` / `read_bytes`; usa `MemoryLocation::GpuToCpu` para el readback y **no asume VRAM separada**: el driver elige el memory type. Todas las asignaciones se liberan antes de destruir el dispositivo (el renderer se suelta antes que el contexto). | Asignar `DeviceMemory` a mano, o `vk_mem_alloc`. |
| D22 | Codificación PNG con el crate `png` | Es Rust puro, no añade dependencias nativas y solo necesita `Encoder`/`Decoder`. Los bytes del framebuffer ya están en sRGB: se escriben tal cual, sin reconversión. | `image` con features mínimas (más superficie), o escribir PNG a mano. |
| D23 | **Shaders WGSL compilados en `build.rs`** | Los `.wgsl` viven en `assets/shaders/` (no incrustados). `build.rs` los compila a SPIR-V con `naga` y los deja en `OUT_DIR`; `gn-rhi` los incluye con `include_bytes!`. Un error de shader aborta el build con archivo y línea (`emit_to_string_with_path`). La misma función (`shader_compile`) la usan los tests, así que hay un test que valida todos los shaders del repo y otro que comprueba que un shader roto produce un error legible. | Compilar en runtime (más flexible para el editor, pero reparte la lógica y complica el empaquetado). |
| D24 | Pipeline con dynamic rendering y viewport/scissor dinámicos | `VkPipelineRenderingCreateInfo` con el formato del swapchain; `VIEWPORT`/`SCISSOR` dinámicos para que el resize no recree el pipeline. `PipelineViewportStateCreateInfo` sigue siendo obligatorio con los contadores (VUID-09024). Topología `TRIANGLE_LIST`, `CULL_MODE_NONE` y `FRONT_FACE_CLOCKWISE` (el eje Y del clip space en Vulkan apunta hacia abajo); con culling desactivado el winding no afecta a la visibilidad. Sin depth. Los shader modules se destruyen tras crear el pipeline. | Viewport fijo (recrear pipeline en cada resize). |
| D25 | Ruta de subida del vertex buffer | Staging HOST_VISIBLE (`CpuToGpu`) + `vkCmdCopyBuffer` a un buffer `VERTEX_BUFFER` en `GpuOnly`, con barrera `TRANSFER → VERTEX_ATTRIBUTE_READ`. No se asume memoria unificada: si el memory type no es `HOST_COHERENT` se hace flush explícito. La función de dibujo recibe imagen/view/extent, sin asumir que el destino es el swapchain (preparado para render targets del editor). | Escritura directa mapeada (no funciona en GPUs con VRAM separada). |
| D26 | Colores de vértice como lineales | El attachment es `B8G8R8A8_SRGB`; Vulkan codifica a sRGB al escribir. Los colores del triángulo (rojo/verde/azul) se interpretan como lineales. Documentado para que el editor y los materiales futuros sean consistentes. | Tratar los colores como sRGB ya codificados (doble conversión). |
| D27 | **Convención de mundo** | Mano derecha, Y arriba, la cámara mira hacia -Z. Se usan `glam::Mat4::look_at_rh` y `perspective_*_rh`. Es la convención estándar de Vulkan y coincide con la mayoría de assets glTF. | Mano izquierda / Y abajo (DirectX). |
| D28 | **Corrección de Y de Vulkan: viewport de altura negativa** | El clip space de Vulkan tiene Y hacia abajo; con proyección RH (Y arriba) el triángulo/cubo aparecería invertido. Elegimos viewport con **altura negativa** (core 1.1) en vez de invertir la proyección. Efecto sobre el winding: el flip de Y invierte la orientación aparente, así que `front_face` se fija a `CLOCKWISE` para que las caras frontales del cubo (con winding CCW en RH) sigan siendo frontales tras el flip. Con back-face culling activo, una cara mal orientada se descarta (se ve el hueco). | Invertir Z/Y en la proyección (más difícil de razonar con reverse-Z). |
| D29 | **Reverse-Z con D32_SFLOAT** | Depth `D32_SFLOAT`, clear a **0.0**, `compare_op = GREATER`. El near se mapea a 1 y el far a 0, lo que mejora la precisión cerca de la cámara. Se comprueba `DEPTH_STENCIL_ATTACHMENT` en `formatProperties`; si no está, se usa `D24_UNORM_S8_UINT`. La proyección reverse-Z RH ZO se construye a mano (glam no la trae). | Depth estándar (near→0, far→1, clear 1.0, compare LESS). |
| D30 | **Push constants en vez de UBO (2a)** | model y view se combinan en un `model_view` (mat4, 64 B) + `proj` (mat4, 64 B) = **128 B**, que es el mínimo garantizado de `maxPushConstantsSize`. Se comprueba el límite del dispositivo y se falla si es menor. Los UBO llegan en 2b. | 3 mat4 = 192 B (excede 128 B). |
| D31 | **Un depth por frame en vuelo** | Con 2 frames en vuelo, ambos pueden estar escribiendo depth a la vez, así que hay 2 imágenes de depth (una por frame). Se recrean con el swapchain en cada resize. | Un solo depth (incorrecto con solapamiento de frames). |

## Estado de las validation layers

Instaladas el 2026-12-03 tras instalar el Vulkan SDK 1.4.363.1 en
`C:\VulkanSDK\1.4.363.1`. `vulkaninfo --summary` lista
`VK_LAYER_KHRONOS_validation` 1.4.363 (junto a profiles, shader_object,
synchronization2 y las layers de LunarG). No hace falta `VK_ADD_LAYER_PATH`:
el instalador registra las layers en el registro de Windows. D07 ya es aplicable.

## Pendiente de decisión

- Modelo de ECS (D04) — fase de escena.
- Backend de audio y física — fase 6.
- Formato de empaquetado de assets — fase 3.
