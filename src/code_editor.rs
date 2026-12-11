use std::path::Path;

use eframe::egui::{self, Color32, FontId, Rect, Stroke, TextBuffer, text::LayoutJob};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    Text,
    Rust,
    PowerShell,
    Python,
    JavaScript,
    TypeScript,
    Data,
    Markdown,
    Shell,
    Other(&'static str),
}

impl Language {
    fn detect(path: &Path) -> Self {
        match path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "dockerfile" | "containerfile" => return Self::Other("Dockerfile"),
            "makefile" | "gnumakefile" => return Self::Other("Makefile"),
            "cargo.lock" => return Self::Data,
            _ => {}
        }
        match path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "rs" => Self::Rust,
            "ps1" | "psm1" | "psd1" => Self::PowerShell,
            "py" | "pyw" => Self::Python,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "json" | "jsonc" => Self::Other("JSON"),
            "yaml" | "yml" => Self::Other("YAML"),
            "toml" => Self::Data,
            "md" | "markdown" => Self::Markdown,
            "sh" | "bash" | "zsh" => Self::Shell,
            "html" | "htm" => Self::Other("HTML"),
            "css" | "scss" => Self::Other("CSS"),
            "c" | "h" => Self::Other("C"),
            "cpp" | "hpp" | "cc" => Self::Other("C++"),
            "cs" => Self::Other("C#"),
            "go" => Self::Other("Go"),
            "java" => Self::Other("Java"),
            "sql" => Self::Other("SQL"),
            "xml" | "svg" => Self::Other("XML"),
            _ => Self::Text,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Text => "Texte brut",
            Self::Rust => "Rust",
            Self::PowerShell => "PowerShell",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Data => "TOML",
            Self::Markdown => "Markdown",
            Self::Shell => "Shell",
            Self::Other(name) => name,
        }
    }

    fn line_comment(self) -> &'static str {
        match self {
            Self::PowerShell
            | Self::Python
            | Self::Shell
            | Self::Data
            | Self::Other("YAML" | "Dockerfile" | "Makefile") => "#",
            Self::Other("SQL") => "--",
            Self::Text | Self::Markdown | Self::Other("HTML" | "XML") => "",
            _ => "//",
        }
    }
}

fn highlight(text: &str, language: Language, font: FontId, normal: Color32) -> LayoutJob {
    if language == Language::Text || text.len() > 262_144 {
        return LayoutJob::simple(text.to_owned(), font, normal, f32::INFINITY);
    }
    let mut job = LayoutJob::default();
    let mut cursor = 0;
    let comment = language.line_comment();
    while cursor < text.len() {
        let rest = &text[cursor..];
        let first = rest.chars().next().unwrap();
        let (length, color) = if !comment.is_empty() && rest.starts_with(comment) {
            (
                rest.find('\n').unwrap_or(rest.len()),
                Color32::from_rgb(149, 171, 142),
            )
        } else if matches!(first, '\'' | '"') {
            let mut end = first.len_utf8();
            let mut escaped = false;
            for ch in rest.chars().skip(1) {
                if ch == '\n' {
                    break;
                }
                end += ch.len_utf8();
                if !escaped && ch == first {
                    break;
                }
                escaped = !escaped && ch == '\\';
            }
            (end, Color32::from_rgb(224, 175, 140))
        } else if first.is_alphanumeric() || matches!(first, '_' | '$') {
            let head = first.len_utf8();
            let length = rest[head..]
                .find(|ch: char| !ch.is_alphanumeric() && ch != '_')
                .map_or(rest.len(), |index| head + index);
            let word = &rest[..length];
            let color = if first.is_ascii_digit() {
                Color32::from_rgb(181, 207, 153)
            } else if first == '$'
                || matches!(
                    word.to_ascii_lowercase().as_str(),
                    "fn" | "let"
                        | "mut"
                        | "pub"
                        | "struct"
                        | "enum"
                        | "trait"
                        | "impl"
                        | "use"
                        | "mod"
                        | "function"
                        | "param"
                        | "foreach"
                        | "in"
                        | "if"
                        | "else"
                        | "for"
                        | "while"
                        | "def"
                        | "class"
                        | "import"
                        | "from"
                        | "export"
                        | "return"
                        | "match"
                        | "const"
                        | "var"
                        | "async"
                        | "await"
                        | "true"
                        | "false"
                        | "null"
                        | "new"
                )
            {
                Color32::from_rgb(139, 190, 237)
            } else {
                normal
            };
            (length, color)
        } else {
            (first.len_utf8(), normal)
        };
        let end = cursor + length;
        if let Some(section) = job
            .sections
            .last_mut()
            .filter(|section| section.format.color == color)
        {
            job.text.push_str(&text[cursor..end]);
            section.byte_range.end = end;
        } else {
            job.append(
                &text[cursor..end],
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
        cursor = end;
    }
    job
}

/// Result of showing the editor: whether the text changed, and the primary
/// cursor and selection as character indices (when the editor has focus state).
pub struct EditorOutput {
    pub changed: bool,
    pub id: egui::Id,
    pub cursor: Option<usize>,
    pub selection: Option<(usize, usize)>,
}

pub fn show(ui: &mut egui::Ui, path: &Path, page: Option<u64>, text: &mut dyn TextBuffer) -> bool {
    show_with_cursor(ui, path, page, text).changed
}

pub fn show_with_cursor(
    ui: &mut egui::Ui,
    path: &Path,
    page: Option<u64>,
    text: &mut dyn TextBuffer,
) -> EditorOutput {
    let language = Language::detect(path);
    ui.label(
        egui::RichText::new(if page.is_some() {
            format!("{} · lignes de la page", language.label())
        } else {
            language.label().to_owned()
        })
        .small()
        .weak(),
    );
    let height = ui.available_height().max(48.0);
    let minimap_width = if ui.available_width() >= 330.0 { 64 } else { 0 };
    let frame = egui::Frame::new()
        .fill(Color32::from_gray(18))
        .corner_radius(10)
        .stroke(Stroke::new(1.0_f32, Color32::from_gray(47)))
        .inner_margin(egui::Margin {
            left: 52,
            right: minimap_width,
            top: 5,
            bottom: 5,
        })
        .show(ui, |ui| {
            let width = ui.available_width();
            let font = FontId::monospace(14.0);
            let normal = ui.visuals().text_color();
            let mut layouter = |ui: &egui::Ui, buffer: &dyn TextBuffer, _| {
                ui.fonts_mut(|fonts| {
                    fonts.layout_job(highlight(buffer.as_str(), language, font.clone(), normal))
                })
            };
            egui::ScrollArea::both()
                .id_salt((path, page))
                .max_height((height - 12.0).max(28.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::TextEdit::multiline(text)
                        .id_salt(("code-text", path, page))
                        .code_editor()
                        .font(font.clone())
                        .frame(false)
                        .desired_width(width)
                        .layouter(&mut layouter)
                        .show(ui)
                })
        });
    let scroll = frame.inner;
    let changed = scroll.inner.response.changed();
    let cursor_range = scroll.inner.cursor_range;
    let editor_id = scroll.inner.response.id;
    let rows = &scroll.inner.galley.rows;
    let origin = scroll.inner.galley_pos.y;
    let viewport = scroll.inner_rect;
    let gutter = Rect::from_min_max(
        egui::pos2(frame.response.rect.left(), viewport.top()),
        egui::pos2(viewport.left(), viewport.bottom()),
    );
    let painter = ui.painter_at(gutter);
    let first = rows.partition_point(|row| origin + row.rect().bottom() < viewport.top());
    let last = rows.partition_point(|row| origin + row.pos.y <= viewport.bottom());
    for (index, row) in rows.iter().enumerate().take(last).skip(first) {
        painter.text(
            egui::pos2(gutter.right() - 9.0, origin + row.rect().center().y),
            egui::Align2::RIGHT_CENTER,
            (index + 1).to_string(),
            FontId::monospace(12.0),
            Color32::from_gray(139),
        );
    }
    if minimap_width > 0 && !rows.is_empty() {
        let map = Rect::from_min_max(
            egui::pos2(frame.response.rect.right() - 59.0, viewport.top()),
            egui::pos2(frame.response.rect.right() - 7.0, viewport.bottom()),
        );
        let painter = ui.painter_at(map);
        painter.rect_filled(map, 5, Color32::from_gray(26));
        let spacing = (map.height() / rows.len() as f32).min(2.5);
        let stride = (1.0 / spacing).ceil().max(1.0) as usize;
        let y = |row: usize| map.top() + row as f32 * spacing;
        for (index, row) in rows.iter().enumerate().step_by(stride) {
            let width = (row.rect().width() * 0.13).min(map.width() - 8.0);
            painter.hline(
                (map.left() + 4.0)..=(map.left() + 4.0 + width),
                y(index),
                Stroke::new(1.0_f32, Color32::from_gray(83)),
            );
        }
        painter.rect_filled(
            Rect::from_min_max(
                egui::pos2(map.left(), y(first)),
                egui::pos2(map.right(), y(last).max(y(first) + 4.0)),
            ),
            3,
            Color32::from_white_alpha(26),
        );
    }
    EditorOutput {
        changed,
        id: editor_id,
        cursor: cursor_range.map(|range| range.primary.index),
        selection: cursor_range.map(|range| {
            let (a, b) = (range.primary.index, range.secondary.index);
            (a.min(b), a.max(b))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_renders_editable_text_and_read_only_pages() {
        let ctx = egui::Context::default();
        for width in [304.0, 900.0] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 420.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut code = String::from("param($Tâche)\n# commentaire");
                    if width > 400.0 {
                        show(ui, Path::new("equipe.ps1"), None, &mut code);
                    } else {
                        show(ui, Path::new("equipe.ps1"), Some(0), &mut code.as_str());
                    }
                    assert_eq!(code, "param($Tâche)\n# commentaire");
                });
            });
            assert!(!output.shapes.is_empty());
        }
    }
    #[test]
    fn detects_language_from_extension_and_filename() {
        assert_eq!(
            Language::detect(Path::new("equipe.PS1")),
            Language::PowerShell
        );
        assert_eq!(Language::detect(Path::new("lib.rs")), Language::Rust);
        assert_eq!(
            Language::detect(Path::new("Dockerfile")).label(),
            "Dockerfile"
        );
        assert_eq!(Language::detect(Path::new("unknown")), Language::Text);
    }

    #[test]
    fn highlighting_preserves_every_byte() {
        let code = "param($Tâche = \"exemple\")\r\n# commentaire";
        let job = highlight(
            code,
            Language::PowerShell,
            FontId::monospace(14.0),
            Color32::WHITE,
        );
        assert_eq!(job.text, code);
        assert!(job.sections.len() > 3);
    }
}
