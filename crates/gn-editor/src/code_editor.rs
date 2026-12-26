//! Editor de código Lua del área central: pestaña hermana de Viewport y
//! Cámara. Aquí viven el documento abierto (texto en memoria frente al
//! guardado), el resaltado de sintaxis y las reglas puras de edición
//! (tabulación con espacios, auto-indentación y posición del cursor); la
//! integración con el resto del editor (abrir, guardar, variables públicas)
//! está en `app`.

use eframe::egui;

use gn_i18n::{I18n, TextKey};

/// Archivo Lua abierto en una pestaña de código.
#[derive(Debug, Clone, PartialEq)]
pub struct LuaDocument {
    /// Ruta relativa al proyecto, con barras `/`.
    pub path: String,
    /// Texto en memoria (lo que se edita).
    pub text: String,
    /// Último texto guardado en disco: `text != saved_text` es el punto •.
    pub saved_text: String,
    /// Línea y columna (1-based) del cursor en el último frame: la barra de
    /// herramientas las muestra sin esperar al layout de este frame.
    pub cursor: (usize, usize),
    /// Índice de carácter pendiente de aplicar al `TextEditState` de egui
    /// cuando el texto se recargó por fuera (D132): conserva el cursor sin
    /// marcar el documento como modificado.
    pub pending_cursor: Option<usize>,
    /// Línea (1-based) que la próxima pasada debe llevar a la vista del
    /// ScrollArea (salto desde la consola).
    pub pending_scroll_line: Option<usize>,
}

impl Default for LuaDocument {
    fn default() -> Self {
        Self {
            path: String::new(),
            text: String::new(),
            saved_text: String::new(),
            cursor: (1, 1),
            pending_cursor: None,
            pending_scroll_line: None,
        }
    }
}

impl LuaDocument {
    /// ¿Hay cambios en memoria sin guardar? (indicador • de la pestaña)
    pub fn is_modified(&self) -> bool {
        self.text != self.saved_text
    }

    /// Nombre visible del archivo (`assets/scripts/x.lua` → `x.lua`).
    pub fn file_name(&self) -> String {
        crate::scripting::script_file_name(&self.path).unwrap_or_else(|| self.path.clone())
    }
}

/// Lo que el editor de código pide hacer fuera de su pasada de UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LuaEditorAction {
    /// Guardar el documento (botón o Ctrl+S).
    pub save: bool,
}

/// Pinta la pestaña de código completa (barra de herramientas + área de
/// edición) de `document`. Devuelve la acción pedida; guardar y cerrar
/// tocan disco o pestañas y se aplican fuera.
pub fn lua_editor(ui: &mut egui::Ui, document: &mut LuaDocument, i18n: I18n) -> LuaEditorAction {
    let mut action = LuaEditorAction::default();
    // Ctrl+S con la pestaña activa: se consume para que no lo vea ningún
    // otro widget y se traduce en la acción de guardar.
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
        action.save = true;
    }
    let id = ui.make_persistent_id(("lua_code_editor", document.path.as_str()));
    let mut cursor = document.cursor;
    // Salto pendiente desde la consola: se aplica al layout del TextEdit.
    let scroll_to_line = document.pending_scroll_line.take();
    // Si el documento se recargó por fuera (p. ej. al actualizar los
    // literales de Transform2D desde el gizmo o el Inspector, D132), se
    // recoloca el cursor de egui en el índice mapeado antes de pintar.
    if let Some(char_index) = document.pending_cursor.take() {
        let char_index = char_index.min(document.text.chars().count());
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(char_index),
            )));
        state.store(ui.ctx(), id);
        cursor = line_column(&document.text, char_index);
    }
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&document.path)
                .monospace()
                .small()
                .color(crate::theme::TEXT_MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(format!("{} (Ctrl+S)", i18n.t(TextKey::Save)))
                .clicked()
            {
                action.save = true;
            }
            // Indicador sutil de la posición del cursor (frame anterior).
            ui.label(
                egui::RichText::new(format!(
                    "{} {}  {} {}",
                    i18n.t(TextKey::Line),
                    document.cursor.0,
                    i18n.t(TextKey::Column),
                    document.cursor.1
                ))
                .small()
                .monospace()
                .color(crate::theme::TEXT_MUTED),
            );
        });
    });
    ui.separator();
    egui::Frame::new()
        .fill(crate::theme::CODE_BG)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("lua_code_scroll", document.path.as_str()))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let font = egui::FontId::monospace(13.0);
                    let mut layouter =
                        |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
                            let mut job = highlight_lua(buffer.as_str(), &font);
                            job.wrap.max_width = wrap_width;
                            ui.fonts_mut(|fonts| fonts.layout_job(job))
                        };
                    ui.horizontal_top(|ui| {
                        // Columna reservada para los números: el texto del
                        // editor empieza a su derecha y la cifra se pinta
                        // después, alineada con las filas reales del galley.
                        let digits = document.text.lines().count().max(1).to_string().len();
                        let gutter_width = digits as f32
                            * ui.fonts_mut(|fonts| fonts.glyph_width(&font, '0'))
                            + 16.0;
                        let gutter_left = ui.cursor().left();
                        ui.allocate_space(egui::vec2(gutter_width, 0.0));
                        let rows = document.text.lines().count().max(1) + 1;
                        let output = egui::TextEdit::multiline(&mut document.text)
                            .id(id)
                            .code_editor()
                            .frame(egui::Frame::NONE)
                            .desired_width(ui.available_width())
                            .desired_rows(rows)
                            .layouter(&mut layouter)
                            .show(ui);
                        if let Some(line) = scroll_to_line {
                            // Salto desde la consola: mantiene la línea en
                            // el centro del scroll y pide foco al editor.
                            let char_index = char_index_for_line_column(&document.text, line, 1)
                                .min(document.text.chars().count());
                            let cursor = egui::text::CCursor::new(char_index);
                            let rect = output
                                .galley
                                .pos_from_cursor(cursor)
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(
                                rect.expand2(egui::vec2(0.0, 18.0)),
                                Some(egui::Align::Center),
                            );
                            output.response.request_focus();
                        }
                        if let Some(range) = output.cursor_range {
                            cursor = line_column(&document.text, range.primary.index.0);
                        }
                        // El • de la pestaña y el guardado dependen del
                        // texto, no de su presentación.
                        paint_line_numbers(ui, &output, gutter_left, gutter_width, &font, rows);
                        let focused = output.response.has_focus();
                        let tab_pressed = focused
                            && ui.input(|input| {
                                input.key_pressed(egui::Key::Tab) && !input.modifiers.shift
                            });
                        let enter_pressed = focused
                            && ui.input(|input| {
                                input.key_pressed(egui::Key::Enter)
                                    && !input.modifiers.any()
                                    && !input.modifiers.command
                            });
                        if let Some(range) = output.cursor_range
                            && (tab_pressed || enter_pressed)
                        {
                            let new_index = if tab_pressed {
                                spaces_for_tab(&mut document.text, range.primary.index.0)
                            } else {
                                indent_new_line(&mut document.text, range.primary.index.0)
                            };
                            let mut state = output.state.clone();
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::one(
                                    egui::text::CCursor::new(new_index),
                                )));
                            state.store(ui.ctx(), id);
                        }
                    });
                });
        });
    // El indicador de la barra de herramientas se alimenta del frame
    // siguiente con la posición ya medida.
    document.cursor = cursor;
    action
}

/// Números de línea sincronizados con las filas reales del texto (también
/// con el ajuste de línea: el número va en la primera fila de cada línea
/// lógica) sobre el fondo oscuro de la columna.
fn paint_line_numbers(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    gutter_left: f32,
    gutter_width: f32,
    font: &egui::FontId,
    lines: usize,
) {
    let area = egui::Rect::from_min_max(
        egui::pos2(gutter_left, output.response.rect.top()),
        egui::pos2(gutter_left + gutter_width, output.response.rect.bottom()),
    );
    ui.painter()
        .rect_filled(area, egui::CornerRadius::ZERO, crate::theme::CODE_GUTTER_BG);
    let number_font = egui::FontId::monospace(font.size - 1.0);
    let mut line = 1usize;
    for row in &output.galley.rows {
        if line > lines {
            break;
        }
        let y = output.galley_pos.y + row.pos.y + row.size.y * 0.5;
        ui.painter().text(
            egui::pos2(area.right() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            line.to_string(),
            number_font.clone(),
            crate::theme::TEXT_MUTED,
        );
        if row.ends_with_newline {
            line += 1;
        }
    }
}

/// Índice de carácter (0-based) de la línea y columna (1-based) dadas,
/// acotado al final del texto. Inverso de [`line_column`].
pub fn char_index_for_line_column(text: &str, line: usize, column: usize) -> usize {
    let line = line.max(1);
    let column = column.max(1);
    let mut current_line = 1usize;
    let mut current_column = 1usize;
    for (index, character) in text.chars().enumerate() {
        if current_line == line && current_column >= column {
            return index;
        }
        if character == '\n' {
            if current_line == line {
                return index;
            }
            current_line += 1;
            current_column = 1;
        } else {
            current_column += 1;
        }
    }
    text.chars().count()
}

/// Línea y columna (1-based) del índice de carácter `char_index`.
pub fn line_column(text: &str, char_index: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut column = 1usize;
    for (index, character) in text.chars().enumerate() {
        if index >= char_index {
            break;
        }
        if character == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

/// Índice de byte de un índice de carácter (o el final del texto).
fn byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// Inserción en un índice de carácter; devuelve el índice de carácter tras
/// el texto insertado.
fn insert_at_char(text: &mut String, char_index: usize, insert: &str) -> usize {
    let byte = byte_index(text, char_index);
    text.insert_str(byte, insert);
    char_index + insert.chars().count()
}

/// Tab en el editor: el carácter `\t` que acaba de insertar el `TextEdit`
/// se sustituye por 4 espacios (la pestaña nunca cambia el foco).
pub fn spaces_for_tab(text: &mut String, char_index: usize) -> usize {
    if char_index == 0 {
        return char_index;
    }
    let byte = byte_index(text, char_index - 1);
    if !text[byte..].starts_with('\t') {
        return char_index;
    }
    text.replace_range(byte..byte + 1, "    ");
    char_index + 3
}

/// Enter en el editor: el `\n` recién insertado recibe la sangría de la
/// línea anterior (más un nivel si esa línea abre bloque). Devuelve el
/// índice de carácter tras la sangría.
pub fn indent_new_line(text: &mut String, char_index: usize) -> usize {
    if char_index == 0 {
        return char_index;
    }
    let byte = byte_index(text, char_index - 1);
    if !text[byte..].starts_with('\n') {
        return char_index;
    }
    let before: String = text[..byte]
        .chars()
        .rev()
        .take_while(|c| *c != '\n')
        .collect();
    let previous: String = before.chars().rev().collect();
    let indent = indent_after_enter(&previous);
    if indent.is_empty() {
        return char_index;
    }
    insert_at_char(text, char_index, &indent)
}

/// Sangría de la línea nueva tras pulsar Enter al final de `previous_line`:
/// la sangría que ya tenía, más un nivel si la línea abre bloque
/// (`function`, `if … then`, `for/while … do`, `else`).
pub fn indent_after_enter(previous_line: &str) -> String {
    let leading: String = previous_line
        .chars()
        .take_while(|character| *character == ' ' || *character == '\t')
        .collect();
    let code = lua_code_without_comment(previous_line).trim_end();
    if opens_block(code) {
        format!("{leading}    ")
    } else {
        leading
    }
}

/// Texto de una línea sin su comentario `--` (respetando `--` dentro de
/// strings cortas, para no cortar `url = "--"`).
fn lua_code_without_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut characters = line.char_indices();
    while let Some((index, character)) = characters.next() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '-' if line[index..].starts_with("--") => return &line[..index],
            _ => {}
        }
    }
    line
}

/// ¿La línea de código (ya sin comentario) abre un bloque sangrable?
fn opens_block(code: &str) -> bool {
    let code = code.trim_end();
    if code.ends_with("then") || code.ends_with("do") || code.ends_with("else") {
        return true;
    }
    // `function foo()` abre; `local f = function() return 1 end` no.
    code.matches("function").count() > code.matches("end").count()
}

/// Colores del resaltado Lua: los del tema del editor.
fn lua_color(class: TokenClass) -> egui::Color32 {
    match class {
        TokenClass::Plain => crate::theme::CODE_TEXT,
        TokenClass::Keyword => crate::theme::CODE_KEYWORD,
        TokenClass::Api => crate::theme::CODE_API,
        TokenClass::String => crate::theme::CODE_STRING,
        TokenClass::Number => crate::theme::CODE_NUMBER,
        TokenClass::Comment => crate::theme::CODE_COMMENT,
    }
}

/// Clase de un token de Lua (decide su color).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenClass {
    Plain,
    Keyword,
    Api,
    String,
    Number,
    Comment,
}

/// Palabras clave de Lua 5.4.
const LUA_KEYWORDS: [&str; 22] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// API del motor expuesta a los scripts (tablas y funciones del ciclo de
/// vida): se resalta distinto de las palabras clave.
const LUA_API: [&str; 21] = [
    "entity",
    "physics",
    "input",
    "world",
    "time",
    "log",
    "audio",
    "game",
    "isolation",
    "reach",
    "pause",
    "resume",
    "quit",
    "start",
    "update",
    "fixed_update",
    "on_collision",
    "on_trigger",
    "on_message",
    "on_collision_exit",
    "on_trigger_exit",
];

/// Clasifica un identificador de Lua.
fn classify_identifier(identifier: &str) -> TokenClass {
    if LUA_KEYWORDS.contains(&identifier) {
        TokenClass::Keyword
    } else if LUA_API.contains(&identifier) {
        TokenClass::Api
    } else {
        TokenClass::Plain
    }
}

/// Resaltado de sintaxis de Lua como `LayoutJob`: rangos contiguos del
/// texto con su color. Nunca pierde texto: lo no clasificado va en liso.
pub fn highlight_lua(text: &str, font: &egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (range, class) in lua_spans(text) {
        job.append(
            &text[range],
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: lua_color(class),
                ..Default::default()
            },
        );
    }
    job
}

/// Tokeniza Lua en rangos contiguos (índice de byte) con su clase. Las
/// strings cortas, números y comentarios `--` llevan su clase; los
/// identificadores se clasifican como palabra clave, API del motor o liso.
pub fn lua_spans(text: &str) -> Vec<(std::ops::Range<usize>, TokenClass)> {
    fn push(
        spans: &mut Vec<(std::ops::Range<usize>, TokenClass)>,
        start: usize,
        end: usize,
        class: TokenClass,
    ) {
        if end > start {
            spans.push((start..end, class));
        }
    }
    fn flush_plain(
        spans: &mut Vec<(std::ops::Range<usize>, TokenClass)>,
        start: usize,
        end: usize,
    ) {
        push(spans, start, end, TokenClass::Plain);
    }
    let mut spans: Vec<(std::ops::Range<usize>, TokenClass)> = Vec::new();
    let mut plain_start = 0usize;
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < text.len() {
        let character = text[index..].chars().next().unwrap_or('\0');
        // Comentario de línea: -- hasta el final de la línea.
        if text[index..].starts_with("--") {
            flush_plain(&mut spans, plain_start, index);
            let end = text[index..]
                .find('\n')
                .map(|offset| index + offset)
                .unwrap_or(text.len());
            push(&mut spans, index, end, TokenClass::Comment);
            index = end;
            plain_start = index;
            continue;
        }
        // String corta: "..." o '...' con escapes.
        if character == '"' || character == '\'' {
            flush_plain(&mut spans, plain_start, index);
            let quote = character;
            let mut end = index + 1;
            let mut escaped = false;
            for (offset, next) in text[index + 1..].char_indices() {
                end = index + 1 + offset + next.len_utf8();
                if escaped {
                    escaped = false;
                } else if next == '\\' {
                    escaped = true;
                } else if next == quote {
                    break;
                } else if next == '\n' {
                    end = index + 1 + offset;
                    break;
                }
            }
            push(&mut spans, index, end, TokenClass::String);
            index = end;
            plain_start = index;
            continue;
        }
        // Identificador o palabra clave.
        if character.is_ascii_alphabetic() || character == '_' {
            flush_plain(&mut spans, plain_start, index);
            let mut end = index;
            while end < text.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            push(
                &mut spans,
                index,
                end,
                classify_identifier(&text[index..end]),
            );
            index = end;
            plain_start = index;
            continue;
        }
        // Número: dígitos con decimal y exponente (y hex 0x).
        if character.is_ascii_digit() {
            flush_plain(&mut spans, plain_start, index);
            let mut end = index;
            while end < text.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'.' || bytes[end] == b'_')
                && !text[end..].starts_with("..")
            {
                end += 1;
            }
            push(&mut spans, index, end, TokenClass::Number);
            index = end;
            plain_start = index;
            continue;
        }
        index += character.len_utf8();
    }
    flush_plain(&mut spans, plain_start, text.len());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column_are_one_based() {
        let text = "local x = 1\nentity:move()\n";
        assert_eq!(line_column(text, 0), (1, 1));
        assert_eq!(line_column(text, 11), (1, 12));
        assert_eq!(line_column(text, 12), (2, 1));
        assert_eq!(line_column(text, 14), (2, 3));
    }

    #[test]
    fn tab_becomes_four_spaces() {
        let mut text = "local \tvalor".to_string();
        let index = spaces_for_tab(&mut text, 7);
        assert_eq!(text, "local     valor");
        assert_eq!(index, 10);
        // Sin tab detrás del cursor no toca nada.
        let mut text = "abc".to_string();
        assert_eq!(spaces_for_tab(&mut text, 2), 2);
        assert_eq!(text, "abc");
    }

    #[test]
    fn enter_keeps_indent_and_opens_blocks() {
        assert_eq!(indent_after_enter(""), "");
        assert_eq!(indent_after_enter("local x = 1"), "");
        assert_eq!(indent_after_enter("    local x = 1"), "    ");
        assert_eq!(indent_after_enter("    if x then"), "        ");
        assert_eq!(indent_after_enter("function start()"), "    ");
        assert_eq!(indent_after_enter("for i = 1, 3 do"), "    ");
        assert_eq!(indent_after_enter("while x do"), "    ");
        assert_eq!(indent_after_enter("else"), "    ");
        // Un comentario tras el código no cambia la decisión.
        assert_eq!(indent_after_enter("if x then -- abre"), "    ");
        // `--` dentro de una string no es comentario.
        assert_eq!(indent_after_enter("    url = \"--x\""), "    ");
    }

    #[test]
    fn indent_new_line_inserts_after_the_break() {
        let mut text = "if x then\n".to_string();
        let end = text.chars().count();
        let index = indent_new_line(&mut text, end);
        assert_eq!(text, "if x then\n    ");
        assert_eq!(index, 14);
    }

    /// Colores por tipo de token sobre una muestra real de script.
    #[test]
    fn lua_tokens_get_their_class_and_no_text_is_lost() {
        let source = "function update(dt)\n  local v = entity.position -- mover\n  if v then log(\"hola\") end\n  return 42\nend\n";
        let spans = lua_spans(source);
        // Contiguos y completos: nunca se pierde texto.
        let mut covered = 0;
        for (range, _) in &spans {
            assert_eq!(range.start, covered, "hueco o solape en {spans:?}");
            covered = range.end;
        }
        assert_eq!(covered, source.len());
        let class_of = |needle: &str| {
            let start = source.find(needle).expect(needle);
            let end = start + needle.len();
            spans
                .iter()
                .find(|(range, _)| range.start <= start && end <= range.end)
                .map(|(_, class)| *class)
                .expect("token cubierto")
        };
        assert_eq!(class_of("function"), TokenClass::Keyword);
        assert_eq!(class_of("local"), TokenClass::Keyword);
        assert_eq!(class_of("if"), TokenClass::Keyword);
        assert_eq!(class_of("end"), TokenClass::Keyword);
        assert_eq!(class_of("entity"), TokenClass::Api);
        assert_eq!(class_of("log"), TokenClass::Api);
        assert_eq!(class_of("update"), TokenClass::Api);
        assert_eq!(class_of("42"), TokenClass::Number);
        assert_eq!(class_of("-- mover"), TokenClass::Comment);
        assert_eq!(class_of("\"hola\""), TokenClass::String);
        assert_eq!(class_of("dt"), TokenClass::Plain);
    }

    #[test]
    fn the_highlight_job_keeps_every_byte() {
        let font = egui::FontId::monospace(13.0);
        let source = "local a = 'x'\n-- fin";
        let job = highlight_lua(source, &font);
        let rebuilt: String = job
            .sections
            .iter()
            .map(|section| &source[section.byte_range.start.0..section.byte_range.end.0])
            .collect();
        assert_eq!(rebuilt, source);
        assert!(
            job.sections
                .iter()
                .any(|section| section.format.color == crate::theme::CODE_KEYWORD)
        );
    }
}
