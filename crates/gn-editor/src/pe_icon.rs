//! Incrustación de iconos `.ico` en ejecutables PE (Windows) en Rust puro.
//!
//! No depende de `rcedit` ni del compilador de recursos de Windows: parsea el
//! `.ico`, construye una sección `.rsrc` con `RT_ICON` (tipo 3) y
//! `RT_GROUP_ICON` (tipo 14) y la añade al PE, actualizando la tabla de
//! secciones, `SizeOfImage` y el directorio de recursos.

use std::path::Path;

/// Incrusta `ico_path` dentro de `exe_path` (PE32+ x86_64). El `.ico` puede
/// contener imágenes PNG o BMP (DIB), como es habitual en iconos
/// multi-resolución.
/// Indica si `exe_path` contiene una entrada `RT_GROUP_ICON` (tipo 14) en su
/// directorio de recursos. Útil para tests y validación.
pub fn has_group_icon(exe_path: &Path) -> Result<bool, String> {
    let exe = std::fs::read(exe_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", exe_path.display()))?;
    if exe.len() < 64 || &exe[0..2] != b"MZ" {
        return Ok(false);
    }
    let pe_offset = u32::from_le_bytes(exe[0x3C..0x40].try_into().unwrap()) as usize;
    if pe_offset + 24 > exe.len() || &exe[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return Ok(false);
    }
    let coff_offset = pe_offset + 4;
    let size_of_optional_header =
        u16::from_le_bytes(exe[coff_offset + 16..coff_offset + 18].try_into().unwrap()) as usize;
    let optional_offset = coff_offset + 20;
    let magic = u16::from_le_bytes(
        exe[optional_offset..optional_offset + 2]
            .try_into()
            .unwrap(),
    );
    if magic != 0x20B {
        return Ok(false);
    }
    let resource_rva = u32::from_le_bytes(
        exe[optional_offset + 128..optional_offset + 132]
            .try_into()
            .unwrap(),
    ) as usize;
    if resource_rva == 0 {
        return Ok(false);
    }
    // Localizar la sección que contiene resource_rva.
    let section_table_offset = optional_offset + size_of_optional_header;
    let number_of_sections =
        u16::from_le_bytes(exe[coff_offset + 2..coff_offset + 4].try_into().unwrap()) as usize;
    let mut section_file_offset = None;
    let mut section_virtual_address = 0usize;
    for i in 0..number_of_sections {
        let sh = section_table_offset + i * 40;
        if sh + 40 > exe.len() {
            break;
        }
        let va = u32::from_le_bytes(exe[sh + 12..sh + 16].try_into().unwrap()) as usize;
        let vsize = u32::from_le_bytes(exe[sh + 8..sh + 12].try_into().unwrap()) as usize;
        let raw_ptr = u32::from_le_bytes(exe[sh + 20..sh + 24].try_into().unwrap()) as usize;
        if resource_rva >= va && resource_rva < va + vsize.max(1) {
            section_file_offset = Some(raw_ptr + (resource_rva - va));
            section_virtual_address = va;
            break;
        }
    }
    let Some(file_off) = section_file_offset else {
        return Ok(false);
    };
    let _ = section_virtual_address;
    if file_off + 16 > exe.len() {
        return Ok(false);
    }
    // Root dir: NumberOfNamedEntries u16 at +12, NumberOfIdEntries u16 at +14.
    let named = u16::from_le_bytes(exe[file_off + 12..file_off + 14].try_into().unwrap()) as usize;
    let ids = u16::from_le_bytes(exe[file_off + 14..file_off + 16].try_into().unwrap()) as usize;
    let mut pos = file_off + 16;
    for _ in 0..(named + ids) {
        if pos + 8 > exe.len() {
            return Ok(false);
        }
        let entry_id = u32::from_le_bytes(exe[pos..pos + 4].try_into().unwrap());
        let offset = u32::from_le_bytes(exe[pos + 4..pos + 8].try_into().unwrap());
        pos += 8;
        if entry_id == 14 {
            // type RT_GROUP_ICON encontrado.
            let _ = offset;
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn embed_icon(exe_path: &Path, ico_path: &Path) -> Result<(), String> {
    let mut exe = std::fs::read(exe_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", exe_path.display()))?;
    let ico = std::fs::read(ico_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", ico_path.display()))?;

    let icons = parse_ico(&ico)?;
    if icons.is_empty() {
        return Err("el .ico no contiene imágenes".into());
    }
    let group = build_group_icon(&icons);

    // Construir la nueva sección de recursos (los data entries se parchean
    // después, cuando se conoce el RVA de la sección).
    let (mut section_data, patches) = build_resource_section(&icons, &group);

    // Localizar cabeceras PE.
    if exe.len() < 64 || &exe[0..2] != b"MZ" {
        return Err("el ejecutable no es un PE válido (firma MZ ausente)".into());
    }
    let pe_offset = u32::from_le_bytes(
        exe[0x3C..0x40]
            .try_into()
            .map_err(|_| "cabecera DOS truncada".to_string())?,
    ) as usize;
    if pe_offset + 24 > exe.len() || &exe[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return Err("firma PE\\0\\0 ausente".into());
    }
    let coff_offset = pe_offset + 4;
    let number_of_sections =
        u16::from_le_bytes(exe[coff_offset + 2..coff_offset + 4].try_into().unwrap()) as usize;
    let size_of_optional_header =
        u16::from_le_bytes(exe[coff_offset + 16..coff_offset + 18].try_into().unwrap()) as usize;
    let optional_offset = coff_offset + 20;
    let magic = u16::from_le_bytes(
        exe[optional_offset..optional_offset + 2]
            .try_into()
            .map_err(|_| "cabecera opcional truncada".to_string())?,
    );
    if magic != 0x20B {
        return Err("solo se soporta PE32+ (x86_64)".into());
    }

    let file_alignment = u32::from_le_bytes(
        exe[optional_offset + 36..optional_offset + 40]
            .try_into()
            .map_err(|_| "FileAlignment truncado".to_string())?,
    ) as usize;
    let section_alignment = u32::from_le_bytes(
        exe[optional_offset + 32..optional_offset + 36]
            .try_into()
            .map_err(|_| "SectionAlignment truncado".to_string())?,
    ) as usize;
    let size_of_image_offset = optional_offset + 56;
    let size_of_headers_offset = optional_offset + 60;
    let checksum_offset = optional_offset + 64;
    let resource_dir_offset = optional_offset + 128; // DataDirectory[2]

    let size_of_headers = u32::from_le_bytes(
        exe[size_of_headers_offset..size_of_headers_offset + 4]
            .try_into()
            .unwrap(),
    ) as usize;
    let section_table_offset = optional_offset + size_of_optional_header;

    // Asegurar espacio para un encabezado de sección más.
    let needed_header_space = (number_of_sections + 1) * 40;
    let available_header_space = size_of_headers.saturating_sub(section_table_offset);
    if needed_header_space > available_header_space {
        // Expandir la zona de cabeceras en un FileAlignment.
        let delta = file_alignment;
        // Insertar bytes a cero justo después de SizeOfHeaders.
        let insert_at = size_of_headers;
        exe.splice(insert_at..insert_at, vec![0u8; delta]);
        // Actualizar punteros PointerToRawData de todas las secciones.
        for i in 0..number_of_sections {
            let sh = section_table_offset + i * 40;
            let ptr_off = sh + 20;
            let old = u32::from_le_bytes(exe[ptr_off..ptr_off + 4].try_into().unwrap()) as usize;
            if old != 0 {
                let new = (old + delta) as u32;
                exe[ptr_off..ptr_off + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
        // Actualizar SizeOfHeaders.
        let new_size = (size_of_headers + delta) as u32;
        exe[size_of_headers_offset..size_of_headers_offset + 4]
            .copy_from_slice(&new_size.to_le_bytes());
    }

    // Recalcular offset de tabla de secciones (puede haber cambiado por splice).
    let size_of_headers = u32::from_le_bytes(
        exe[size_of_headers_offset..size_of_headers_offset + 4]
            .try_into()
            .unwrap(),
    ) as usize;
    let section_table_offset = optional_offset + size_of_optional_header;
    // (optional_offset no cambió; size_of_optional_header tampoco)

    let number_of_sections =
        u16::from_le_bytes(exe[coff_offset + 2..coff_offset + 4].try_into().unwrap()) as usize;

    // Dirección virtual de la nueva sección: alinear SizeOfImage.
    let size_of_image = u32::from_le_bytes(
        exe[size_of_image_offset..size_of_image_offset + 4]
            .try_into()
            .unwrap(),
    ) as usize;
    let new_section_rva = align_up(size_of_image, section_alignment);
    // Parchear los OffsetToData de los data entries (RVA absoluto).
    for (entry_offset, data_offset) in &patches {
        let rva = (new_section_rva + data_offset) as u32;
        section_data[*entry_offset..*entry_offset + 4].copy_from_slice(&rva.to_le_bytes());
    }
    let virtual_size = section_data.len();
    let virtual_size_aligned = align_up(virtual_size, section_alignment);
    let new_size_of_image = new_section_rva + virtual_size_aligned;

    // PointerToRawData: alinear tamaño del archivo.
    let raw_ptr = align_up(exe.len(), file_alignment);

    // Añadir la sección de datos al final del archivo (relleno).
    if exe.len() < raw_ptr {
        exe.resize(raw_ptr, 0);
    }
    exe.extend_from_slice(&section_data);
    // Rellenar hasta FileAlignment.
    while !exe.len().is_multiple_of(file_alignment) {
        exe.push(0);
    }

    // Escribir el nuevo encabezado de sección.
    let new_section_header_offset = section_table_offset + number_of_sections * 40;
    // Asegurar espacio.
    if new_section_header_offset + 40 > size_of_headers {
        return Err("no hay espacio para el encabezado de sección .rsrc".into());
    }
    let mut header = [0u8; 40];
    header[0..8].copy_from_slice(b".rsrc\0\0\0");
    write_u32_slice(&mut header, 8, virtual_size as u32);
    write_u32_slice(&mut header, 12, new_section_rva as u32);
    write_u32_slice(&mut header, 16, section_data.len() as u32); // SizeOfRawData (sin alinear)
    // SizeOfRawData debe estar alineado a FileAlignment.
    let raw_size_aligned = align_up(section_data.len(), file_alignment) as u32;
    write_u32_slice(&mut header, 16, raw_size_aligned);
    write_u32_slice(&mut header, 20, raw_ptr as u32);
    write_u32_slice(&mut header, 36, 0x4000_0040); // INITIALIZED_DATA | READ
    exe[new_section_header_offset..new_section_header_offset + 40].copy_from_slice(&header);

    // Actualizar NumberOfSections.
    let new_count = (number_of_sections + 1) as u16;
    exe[coff_offset + 2..coff_offset + 4].copy_from_slice(&new_count.to_le_bytes());

    // Actualizar SizeOfImage.
    exe[size_of_image_offset..size_of_image_offset + 4]
        .copy_from_slice(&(new_size_of_image as u32).to_le_bytes());

    // Actualizar directorio de recursos (RVA + tamaño).
    exe[resource_dir_offset..resource_dir_offset + 4]
        .copy_from_slice(&(new_section_rva as u32).to_le_bytes());
    exe[resource_dir_offset + 4..resource_dir_offset + 8]
        .copy_from_slice(&(virtual_size as u32).to_le_bytes());

    // Recalcular checksum PE.
    let checksum = pe_checksum(&exe);
    exe[checksum_offset..checksum_offset + 4].copy_from_slice(&checksum.to_le_bytes());

    std::fs::write(exe_path, &exe)
        .map_err(|error| format!("no se pudo escribir {}: {error}", exe_path.display()))?;
    Ok(())
}

// ---------- .ico ----------

struct IconImage {
    width: u8,
    height: u8,
    colors: u8,
    planes: u16,
    bit_count: u16,
    data: Vec<u8>,
}

fn parse_ico(bytes: &[u8]) -> Result<Vec<IconImage>, String> {
    if bytes.len() < 6 {
        return Err(".ico truncado".into());
    }
    let reserved = u16::from_le_bytes(bytes[0..2].try_into().unwrap());
    let kind = u16::from_le_bytes(bytes[2..4].try_into().unwrap());
    let count = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
    if reserved != 0 || kind != 1 {
        return Err("cabecera .ico inválida".into());
    }
    let mut icons = Vec::with_capacity(count as usize);
    let mut offset = 6usize;
    for _ in 0..count {
        if offset + 16 > bytes.len() {
            return Err(".ico truncado (ICONDIRENTRY)".into());
        }
        let width = bytes[offset];
        let height = bytes[offset + 1];
        let colors = bytes[offset + 2];
        let planes = u16::from_le_bytes(bytes[offset + 4..offset + 6].try_into().unwrap());
        let bit_count = u16::from_le_bytes(bytes[offset + 6..offset + 8].try_into().unwrap());
        let size = u32::from_le_bytes(bytes[offset + 8..offset + 12].try_into().unwrap()) as usize;
        let image_offset =
            u32::from_le_bytes(bytes[offset + 12..offset + 16].try_into().unwrap()) as usize;
        offset += 16;
        if image_offset + size > bytes.len() {
            return Err(".ico truncado (imagen)".into());
        }
        icons.push(IconImage {
            width,
            height,
            colors,
            planes,
            bit_count,
            data: bytes[image_offset..image_offset + size].to_vec(),
        });
    }
    Ok(icons)
}

fn build_group_icon(icons: &[IconImage]) -> Vec<u8> {
    // GRPICONDIR: reserved u16, type u16, count u16, luego GRPICONDIRENTRY por imagen.
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    out.extend_from_slice(&(icons.len() as u16).to_le_bytes());
    for (index, icon) in icons.iter().enumerate() {
        out.push(icon.width);
        out.push(icon.height);
        out.push(icon.colors);
        out.push(0); // reserved
        out.extend_from_slice(&icon.planes.to_le_bytes());
        out.extend_from_slice(&icon.bit_count.to_le_bytes());
        out.extend_from_slice(&(icon.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&((index + 1) as u16).to_le_bytes()); // icon id
    }
    out
}

// ---------- recursos PE ----------

fn build_resource_section(icons: &[IconImage], group: &[u8]) -> (Vec<u8>, Vec<(usize, usize)>) {
    let n = icons.len();
    let root_size = 16 + 2 * 8;
    let type3_size = 16 + n * 8;
    let type14_size = 16 + 1 * 8;
    let lang_size = 16 + 1 * 8;
    let data_entry_size = 16;

    // Offsets de directorios/entradas dentro de la sección.
    let root_off = 0usize;
    let type3_off = root_off + root_size;
    let type14_off = type3_off + type3_size;
    let mut lang_offs = Vec::with_capacity(n + 1);
    let mut cursor = type14_off + type14_size;
    for _ in 0..n {
        lang_offs.push(cursor);
        cursor += lang_size;
    }
    let group_lang_off = cursor;
    cursor += lang_size;
    let mut icon_entry_offs = Vec::with_capacity(n);
    for _ in 0..n {
        icon_entry_offs.push(cursor);
        cursor += data_entry_size;
    }
    let group_entry_off = cursor;
    cursor += data_entry_size;

    // Alinear inicio de datos a 4.
    while !cursor.is_multiple_of(4) {
        cursor += 1;
    }
    let mut icon_data_offs = Vec::with_capacity(n);
    for icon in icons {
        icon_data_offs.push(cursor);
        cursor += icon.data.len();
        while !cursor.is_multiple_of(4) {
            cursor += 1;
        }
    }
    let group_data_off = cursor;
    cursor += group.len();
    while !cursor.is_multiple_of(4) {
        cursor += 1;
    }
    let section_size = cursor;

    let mut section = vec![0u8; section_size];

    // Root dir.
    write_resource_directory(&mut section, root_off, 0, 2);
    // entries: type 3, type 14.
    write_entry(
        &mut section,
        root_off + 16,
        3,
        type3_off as u32 | 0x8000_0000,
    );
    write_entry(
        &mut section,
        root_off + 24,
        14,
        type14_off as u32 | 0x8000_0000,
    );

    // Type3 dir.
    write_resource_directory(&mut section, type3_off, 0, n as u16);
    for (i, lang_off) in lang_offs.iter().enumerate() {
        write_entry(
            &mut section,
            type3_off + 16 + i * 8,
            (i + 1) as u32,
            *lang_off as u32 | 0x8000_0000,
        );
    }

    // Type14 dir.
    write_resource_directory(&mut section, type14_off, 0, 1);
    write_entry(
        &mut section,
        type14_off + 16,
        1,
        group_lang_off as u32 | 0x8000_0000,
    );

    // Icon lang dirs.
    for i in 0..n {
        write_resource_directory(&mut section, lang_offs[i], 0, 1);
        write_entry(
            &mut section,
            lang_offs[i] + 16,
            1033,
            icon_entry_offs[i] as u32,
        );
    }
    // Group lang dir.
    write_resource_directory(&mut section, group_lang_off, 0, 1);
    write_entry(
        &mut section,
        group_lang_off + 16,
        1033,
        group_entry_off as u32,
    );

    // Icon data entries.
    for (i, icon) in icons.iter().enumerate() {
        let off = icon_entry_offs[i];
        write_u32_slice(&mut section, off, (resource_rva_placeholder())); // placeholder, patched later
        // We'll store RVA patch positions in a sidecar? Instead compute later.
        // For now write size/codepage/reserved; OffsetToData patched by caller using resource_rva.
        // We'll write 0 and patch after knowing RVA.
        write_u32_slice(&mut section, off + 4, icon.data.len() as u32);
        write_u32_slice(&mut section, off + 8, 0);
        write_u32_slice(&mut section, off + 12, 0);
    }
    // Group data entry.
    write_u32_slice(&mut section, group_entry_off, 0); // placeholder RVA
    write_u32_slice(&mut section, group_entry_off + 4, group.len() as u32);
    write_u32_slice(&mut section, group_entry_off + 8, 0);
    write_u32_slice(&mut section, group_entry_off + 12, 0);

    // Copiar datos.
    for (i, icon) in icons.iter().enumerate() {
        section[icon_data_offs[i]..icon_data_offs[i] + icon.data.len()].copy_from_slice(&icon.data);
    }
    section[group_data_off..group_data_off + group.len()].copy_from_slice(group);

    let mut patches = Vec::with_capacity(n + 1);
    for i in 0..n {
        patches.push((icon_entry_offs[i], icon_data_offs[i]));
    }
    patches.push((group_entry_off, group_data_off));

    (section, patches)
}

fn write_resource_directory(section: &mut [u8], off: usize, _named: u16, id_count: u16) {
    // Characteristics, TimeDateStamp, MajorVersion, MinorVersion = 0
    write_u32_slice(section, off, 0);
    write_u32_slice(section, off + 4, 0);
    // MajorVersion u16, MinorVersion u16
    section[off + 8..off + 10].copy_from_slice(&0u16.to_le_bytes());
    section[off + 10..off + 12].copy_from_slice(&0u16.to_le_bytes());
    section[off + 12..off + 14].copy_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    section[off + 14..off + 16].copy_from_slice(&id_count.to_le_bytes()); // NumberOfIdEntries
}

fn write_entry(section: &mut [u8], off: usize, id: u32, offset_to_data: u32) {
    write_u32_slice(section, off, id);
    write_u32_slice(section, off + 4, offset_to_data);
}

fn write_u32_slice(slice: &mut [u8], off: usize, value: u32) {
    slice[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

fn align_up(value: usize, alignment: usize) -> usize {
    if alignment == 0 {
        value
    } else {
        (value + alignment - 1) & !(alignment - 1)
    }
}

fn resource_rva_placeholder() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn temp_exe() -> std::path::PathBuf {
        let src = std::env::current_exe().expect("current_exe");
        let dst = std::env::temp_dir().join(format!("gn_pe_test_{}.exe", std::process::id()));
        std::fs::copy(&src, &dst).expect("copy exe");
        dst
    }

    fn temp_ico() -> std::path::PathBuf {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Ico)
            .expect("write ico");
        let path = std::env::temp_dir().join(format!("gn_pe_test_{}.ico", std::process::id()));
        std::fs::write(&path, &bytes).expect("write ico file");
        path
    }

    #[test]
    fn embeds_icon_into_pe() {
        let exe = temp_exe();
        let ico = temp_ico();
        let original_len = std::fs::metadata(&exe).unwrap().len();
        embed_icon(&exe, &ico).expect("embed");
        let data = std::fs::read(&exe).unwrap();
        // Firma PE intacta.
        let pe_offset = u32::from_le_bytes(data[0x3C..0x40].try_into().unwrap()) as usize;
        assert_eq!(&data[pe_offset..pe_offset + 4], b"PE\0\0");
        // Contiene RT_GROUP_ICON.
        assert!(has_group_icon(&exe).unwrap(), "falta RT_GROUP_ICON");
        assert!(std::fs::metadata(&exe).unwrap().len() > original_len);
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::remove_file(&ico);
    }
}

fn pe_checksum(data: &[u8]) -> u32 {
    let mut sum: u64 = 0;
    let mut i = 0;
    while i + 1 < data.len() {
        let word = u16::from_le_bytes([data[i], data[i + 1]]) as u64;
        sum += word;
        if sum > 0xFFFF {
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
        i += 2;
    }
    if i < data.len() {
        sum += data[i] as u64;
    }
    // Fold carries.
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    // Add file size.
    sum = sum.wrapping_add(data.len() as u64);
    sum as u32
}
