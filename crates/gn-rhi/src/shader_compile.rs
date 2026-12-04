// Compilación WGSL → SPIR-V compartida por `build.rs` y los tests.
// Los mensajes de error incluyen el archivo y la línea del shader.

use naga::{
    ShaderStage,
    back::spv,
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
};

/// Compila un módulo WGSL a SPIR-V para un stage y entry point concretos.
///
/// El texto del error incluye el nombre del archivo y el diagnóstico con
/// número de línea de naga.
pub fn compile_wgsl(
    name: &str,
    source: &str,
    stage: ShaderStage,
    entry_point: &str,
) -> Result<Vec<u32>, String> {
    let module = wgsl::parse_str(source).map_err(|error| {
        format!(
            "shader '{name}': error de sintaxis:\n{}",
            error.emit_to_string_with_path(source, name)
        )
    })?;

    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .map_err(|error| format!("shader '{name}': validación falló: {error}"))?;

    let options = spv::Options::default();
    let pipeline_options = spv::PipelineOptions {
        shader_stage: stage,
        entry_point: entry_point.to_string(),
    };
    spv::write_vec(&module, &info, &options, Some(&pipeline_options))
        .map_err(|error| format!("shader '{name}': SPIR-V falló: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    fn all_shaders_in_repo_compile() {
        let directory = PathBuf::from("../../assets/shaders");
        let mut count = 0;
        for entry in fs::read_dir(&directory).expect("assets/shaders no existe") {
            let path = entry.expect("entrada inválida").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("wgsl") {
                continue;
            }
            let name = path.file_name().unwrap().to_str().expect("nombre no UTF-8");
            let source = fs::read_to_string(&path).expect("no se pudo leer el shader");
            for (stage, entry_point) in [
                (ShaderStage::Vertex, "vs_main"),
                (ShaderStage::Fragment, "fs_main"),
            ] {
                compile_wgsl(name, &source, stage, entry_point)
                    .unwrap_or_else(|error| panic!("{error}"));
            }
            count += 1;
        }
        assert!(count > 0, "no se encontraron shaders WGSL");
    }

    #[test]
    fn invalid_shader_error_names_file_and_line() {
        let bad =
            "@vertex\nfn vs_main() -> @builtin(position) vec4f {\n  return vec4f(no_existe);\n}\n";
        let error = compile_wgsl("broken.wgsl", bad, ShaderStage::Vertex, "vs_main")
            .expect_err("el shader inválido debería fallar");
        assert!(
            error.contains("broken.wgsl"),
            "sin nombre de archivo: {error}"
        );
        assert!(error.contains("3:"), "sin número de línea: {error}");
    }
}
