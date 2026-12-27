//! GameDitor: primer editor visual del motor (hito 5a, D80).
//!
//! La lógica vive en librerías puras y testeables (`scene`, `hierarchy`,
//! `nav`); la ventana y el repintado viven solo en `app`, y el renderer de
//! `gn-rhi` no depende de la ventana porque dibuja offscreen con readback.
//! Ningún texto visible al usuario se escribe aquí: todo sale de `gn-i18n`.

pub mod app;
pub mod code_editor;
pub mod color_picker;
pub mod console;
pub mod explorer;
pub mod export;
pub mod gizmo;
pub mod hierarchy;
pub mod history;
pub mod inspector;
pub mod ipc;
pub mod layout;
pub mod lua_transform;
pub mod nav;
pub mod outline;
pub mod pe_icon;
pub mod project;
pub mod scene;
pub mod scene_io;
pub mod scripting;
pub mod selection;
pub mod settings;
pub mod theme;
