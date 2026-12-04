//! Compila los WGSL de `assets/shaders` a SPIR-V en tiempo de build.
//!
//! Decisión D23: compilación en `build.rs`. Los shaders viven solo en la
//! carpeta de assets; Rust incluye los `.spv` generados desde `OUT_DIR`.
//! Un error de shader aborta el build con archivo y línea.

use std::{env, fs, path::PathBuf};

include!("src/shader_compile.rs");

fn main() {
    println!("cargo:rerun-if-changed=../../assets/shaders");

    let shaders_dir = PathBuf::from("../../assets/shaders");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR no definido"));

    let paths = fs::read_dir(&shaders_dir)
        .unwrap_or_else(|err| panic!("no se pudo leer {}: {err}", shaders_dir.display()));
    let mut found = false;

    for entry in paths {
        let path = entry.expect("entrada inválida en assets/shaders").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("wgsl") {
            continue;
        }
        found = true;
        let name = path.file_name().and_then(|n| n.to_str()).expect("nombre");
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("no se pudo leer {}: {err}", path.display()));

        for (stage, entry_point, suffix) in [
            (naga::ShaderStage::Vertex, "vs_main", "vert"),
            (naga::ShaderStage::Fragment, "fs_main", "frag"),
        ] {
            let words = compile_wgsl(name, &source, stage, entry_point)
                .unwrap_or_else(|error| panic!("{error}"));
            let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            let output = out_dir.join(format!("{name}.{suffix}.spv"));
            fs::write(&output, &bytes)
                .unwrap_or_else(|err| panic!("no se pudo escribir {}: {err}", output.display()));
        }
    }

    assert!(
        found,
        "no se encontraron .wgsl en {}",
        shaders_dir.display()
    );
}
