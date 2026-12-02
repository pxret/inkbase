//! 轻量 Markdown 渲染：把文本直接排版成 egui 原生控件
//! 支持：标题、粗体、斜体、行内代码、删除线、高亮、引用、有序/无序列表、
//!       代码块、分割线、表格、链接（着色显示）

use eframe::egui;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, Stroke, Ui};

#[derive(Clone, Copy, PartialEq)]
enum Inline {
    Normal,
    Bold,
    Italic,
    Code,
    Strike,
    Highlight,
    Link,
}

struct Span {
    text: String,
    kind: Inline,
}

fn push_span(out: &mut Vec<Span>, buf: &mut String, kind: Inline) {
    if !buf.is_empty() {
        out.push(Span {
            text: std::mem::take(buf),
            kind,
        });
    }
}

/// 解析一行中的行内标记
fn parse_inline(line: &str) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<Span> = Vec::new();
    let mut buf = String::new();
    let mut kind = Inline::Normal;
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        let rest = &chars[i..];
        let at = |p: &str| -> bool {
            let pc: Vec<char> = p.chars().collect();
            rest.len() >= pc.len() && rest[..pc.len()] == pc[..]
        };

        if c == '\\' && i + 1 < chars.len() {
            buf.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if at("**") {
            push_span(&mut out, &mut buf, kind);
            kind = if kind == Inline::Bold {
                Inline::Normal
            } else {
                Inline::Bold
            };
            i += 2;
            continue;
        }
        if at("~~") {
            push_span(&mut out, &mut buf, kind);
            kind = if kind == Inline::Strike {
                Inline::Normal
            } else {
                Inline::Strike
            };
            i += 2;
            continue;
        }
        if at("==") {
            push_span(&mut out, &mut buf, kind);
            kind = if kind == Inline::Highlight {
                Inline::Normal
            } else {
                Inline::Highlight
            };
            i += 2;
            continue;
        }
        if c == '`' {
            push_span(&mut out, &mut buf, kind);
            kind = if kind == Inline::Code {
                Inline::Normal
            } else {
                Inline::Code
            };
            i += 1;
            continue;
        }
        if c == '*' {
            push_span(&mut out, &mut buf, kind);
            kind = if kind == Inline::Italic {
                Inline::Normal
            } else {
                Inline::Italic
            };
            i += 1;
            continue;
        }
        // [文字](链接)
        if c == '[' {
            if let Some(close) = find_seq(&chars, i + 1, "](") {
                if let Some(end) = find_char(&chars, close + 2, ')') {
                    push_span(&mut out, &mut buf, kind);
                    let text: String = chars[i + 1..close].iter().collect();
                    out.push(Span {
                        text,
                        kind: Inline::Link,
                    });
                    i = end + 1;
                    continue;
                }
            }
        }
        buf.push(c);
        i += 1;
    }
    push_span(&mut out, &mut buf, kind);
    out
}

fn find_seq(chars: &[char], from: usize, pat: &str) -> Option<usize> {
    let pc: Vec<char> = pat.chars().collect();
    let mut i = from;
    while i + pc.len() <= chars.len() {
        if chars[i..i + pc.len()] == pc[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_char(chars: &[char], from: usize, target: char) -> Option<usize> {
    (from..chars.len()).find(|&i| chars[i] == target)
}

struct Palette {
    text: Color32,
    weak: Color32,
    accent: Color32,
    code_bg: Color32,
    code_fg: Color32,
    quote: Color32,
}

fn palette(ui: &Ui) -> Palette {
    let v = ui.visuals();
    let dark = v.dark_mode;
    Palette {
        text: v.text_color(),
        weak: if dark {
            Color32::from_gray(150)
        } else {
            Color32::from_gray(110)
        },
        accent: v.hyperlink_color,
        code_bg: if dark {
            Color32::from_rgb(45, 48, 56)
        } else {
            Color32::from_rgb(243, 244, 247)
        },
        code_fg: if dark {
            Color32::from_rgb(232, 178, 120)
        } else {
            Color32::from_rgb(160, 70, 30)
        },
        quote: if dark {
            Color32::from_gray(140)
        } else {
            Color32::from_gray(95)
        },
    }
}

fn build_job(
    ui: &Ui,
    spans: &[Span],
    size: f32,
    strong: &FontFamily,
    base_color: Color32,
) -> LayoutJob {
    let p = palette(ui);
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for span in spans {
        let (family, color, bg, italics, underline, strike) = match span.kind {
            Inline::Normal => (FontFamily::Proportional, base_color, Color32::TRANSPARENT, false, false, false),
            Inline::Bold => (strong.clone(), base_color, Color32::TRANSPARENT, false, false, false),
            Inline::Italic => (FontFamily::Proportional, base_color, Color32::TRANSPARENT, true, false, false),
            Inline::Code => (FontFamily::Monospace, p.code_fg, p.code_bg, false, false, false),
            Inline::Strike => (FontFamily::Proportional, p.weak, Color32::TRANSPARENT, false, false, true),
            Inline::Highlight => (
                FontFamily::Proportional,
                base_color,
                if ui.visuals().dark_mode {
                    Color32::from_rgb(90, 80, 20)
                } else {
                    Color32::from_rgb(255, 240, 160)
                },
                false,
                false,
                false,
            ),
            Inline::Link => (FontFamily::Proportional, p.accent, Color32::TRANSPARENT, false, true, false),
        };
        job.append(
            &span.text,
            0.0,
            TextFormat {
                font_id: FontId::new(size, family),
                color,
                background: bg,
                italics,
                underline: if underline {
                    Stroke::new(1.0_f32, p.accent)
                } else {
                    Stroke::NONE
                },
                strikethrough: if strike {
                    Stroke::new(1.0_f32, p.weak)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    }
    job
}

fn render_inline(ui: &mut Ui, text: &str, size: f32, strong: &FontFamily, color: Color32) {
    let spans = parse_inline(text);
    let job = build_job(ui, &spans, size, strong, color);
    ui.add(egui::Label::new(job).wrap());
}

/// 图片加载回调：传入 `![](...)` 里的 src，返回图片字节。
/// 返回 None 时回退成普通文本显示。
pub type ImageLoader<'a> = dyn Fn(&str) -> Option<std::sync::Arc<[u8]>> + 'a;

/// 主入口（无图片，保留给不需要附件的调用方）
#[allow(dead_code)]
pub fn render(ui: &mut Ui, md: &str, strong: &FontFamily, base_size: f32) {
    render_with_images(ui, md, strong, base_size, &|_| None);
}

/// 从 `![](src)` 里取出 src
fn image_src(line: &str) -> Option<&str> {
    let t = line.trim();
    if !t.starts_with("![") {
        return None;
    }
    let rest = t.strip_prefix("![")?;
    let close = rest.find(']')?;
    let rest = &rest[close + 1..];
    let rest = rest.strip_prefix('(')?;
    let end = rest.find(')')?;
    Some(rest[..end].trim())
}

/// 渲染一段行内内容，其中的 `![](src)` 替换成真实图片
fn render_inline_with_images(
    ui: &mut Ui,
    text: &str,
    size: f32,
    strong: &FontFamily,
    color: Color32,
    loader: &ImageLoader<'_>,
) {
    let mut rest = text;
    loop {
        let Some(pos) = rest.find("![") else {
            if !rest.is_empty() {
                render_inline(ui, rest, size, strong, color);
            }
            break;
        };
        if pos > 0 {
            render_inline(ui, &rest[..pos], size, strong, color);
        }
        let tail = &rest[pos..];
        let Some(src) = image_src(tail) else {
            render_inline(ui, tail, size, strong, color);
            break;
        };
        if let Some(bytes) = loader(src) {
            let uri = format!("bytes://inkbase/{}", src);
            ui.add(
                egui::Image::from_bytes(uri, bytes)
                    .max_width(ui.available_width().max(80.0).min(720.0))
                    .fit_to_original_size(1.0),
            );
            ui.add_space(3.0);
        } else {
            // 找不到图片字节时按原样显示这段图片链接
            let end = tail.find(')').map(|p| p + 1).unwrap_or(tail.len());
            render_inline(ui, &tail[..end], size, strong, color);
        }
        let after = tail.find(')').map(|p| p + 1).unwrap_or(tail.len());
        rest = &tail[after..];
    }
}

/// 主入口（带图片）
pub fn render_with_images(
    ui: &mut Ui,
    md: &str,
    strong: &FontFamily,
    base_size: f32,
    loader: &ImageLoader<'_>,
) {
    let p = palette(ui);
    let lines: Vec<&str> = md.split('\n').collect();
    let mut i = 0usize;
    let mut first_block = true;

    while i < lines.len() {
        let raw = lines[i];
        let line = raw.trim_end();
        let trimmed = line.trim_start();

        // 代码块
        if trimmed.starts_with("```") {
            let mut code = String::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                code.push_str(lines[i]);
                code.push('\n');
                i += 1;
            }
            i += 1; // 跳过结束的 ```
            egui::Frame::none()
                .fill(p.code_bg)
                .rounding(4.0)
                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(code.trim_end())
                                .font(FontId::new(base_size * 0.92, FontFamily::Monospace))
                                .color(p.code_fg),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(4.0);
            first_block = false;
            continue;
        }

        // 表格
        if trimmed.starts_with('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let mut rows: Vec<Vec<String>> = Vec::new();
            let header = split_row(trimmed);
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(split_row(lines[i].trim()));
                i += 1;
            }
            render_table(ui, &header, &rows, base_size, strong, &p);
            ui.add_space(6.0);
            first_block = false;
            continue;
        }

        // 分割线
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            i += 1;
            first_block = false;
            continue;
        }

        // 标题
        if let Some((level, text)) = heading(trimmed) {
            let size = match level {
                1 => base_size * 1.7,
                2 => base_size * 1.42,
                3 => base_size * 1.24,
                4 => base_size * 1.12,
                _ => base_size,
            };
            ui.add_space(if level <= 2 { 10.0 } else { 6.0 });
            let spans = parse_inline(text);
            let mut job = build_job(ui, &spans, size, strong, p.text);
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).wrap());
            if level <= 2 {
                ui.add_space(2.0);
                let rect = ui.available_rect_before_wrap();
                let y = rect.top();
                ui.painter().line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
                );
                ui.add_space(6.0);
            } else {
                ui.add_space(2.0);
            }
            i += 1;
            first_block = false;
            continue;
        }

        // 引用
        if trimmed.starts_with('>') {
            let mut text = String::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let t = lines[i].trim_start().trim_start_matches('>').trim_start();
                text.push_str(t);
                text.push('\n');
                i += 1;
            }
            egui::Frame::none()
                .fill(if ui.visuals().dark_mode {
                    Color32::from_rgb(38, 40, 46)
                } else {
                    Color32::from_rgb(248, 248, 250)
                })
                .rounding(3.0)
                .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    let top = ui.cursor().top();
                    ui.add_space(1.0);
                    render_inline_with_images(ui, text.trim_end(), base_size, strong, p.quote, loader);
                    let bottom = ui.cursor().top();
                    // 左侧竖线只覆盖引用块自身高度
                    let x = ui.max_rect().left() - 8.0;
                    ui.painter().line_segment(
                        [egui::pos2(x, top), egui::pos2(x, bottom)],
                        Stroke::new(3.0_f32, p.accent.gamma_multiply(0.6)),
                    );
                });
            ui.add_space(4.0);
            first_block = false;
            continue;
        }

        // 无序列表
        if let Some(text) = bullet(trimmed) {
            ui.horizontal_top(|ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("•")
                        .color(p.accent)
                        .font(FontId::new(base_size, FontFamily::Proportional)),
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    render_inline_with_images(ui, text, base_size, strong, p.text, loader)
                });
            });
            i += 1;
            first_block = false;
            continue;
        }

        // 有序列表
        if let Some((num, text)) = ordered(trimmed) {
            ui.horizontal_top(|ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("{}.", num))
                        .color(p.weak)
                        .font(FontId::new(base_size, FontFamily::Proportional)),
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    render_inline_with_images(ui, text, base_size, strong, p.text, loader)
                });
            });
            i += 1;
            first_block = false;
            continue;
        }

        // 空行
        if trimmed.is_empty() {
            if !first_block {
                ui.add_space(base_size * 0.55);
            }
            i += 1;
            continue;
        }

        // 普通段落
        render_inline_with_images(ui, trimmed, base_size, strong, p.text, loader);
        ui.add_space(base_size * 0.28);
        i += 1;
        first_block = false;
    }
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if !rest.starts_with(' ') && !rest.is_empty() {
        return None;
    }
    Some((level, rest.trim()))
}

fn bullet(line: &str) -> Option<&str> {
    for marker in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest.trim());
        }
    }
    None
}

fn ordered(line: &str) -> Option<(u32, &str)> {
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = &line[digits.len()..];
    let rest = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    Some((digits.parse().ok()?, rest.trim()))
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('|') || !t.contains('-') {
        return false;
    }
    t.chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn split_row(line: &str) -> Vec<String> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn render_table(
    ui: &mut Ui,
    header: &[String],
    rows: &[Vec<String>],
    size: f32,
    strong: &FontFamily,
    p: &Palette,
) {
    egui::Frame::none()
        .stroke(Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(4.0)
        .inner_margin(egui::Margin::same(6.0))
        .show(ui, |ui| {
            egui::Grid::new("inkbase-md-table")
                .striped(true)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    for cell in header {
                        let spans = parse_inline(cell);
                        let mut job = build_job(ui, &spans, size, strong, p.text);
                        job.wrap.max_width = f32::INFINITY;
                        ui.add(egui::Label::new(job));
                    }
                    ui.end_row();
                    for row in rows {
                        for idx in 0..header.len().max(row.len()) {
                            let cell = row.get(idx).cloned().unwrap_or_default();
                            let spans = parse_inline(&cell);
                            let mut job = build_job(ui, &spans, size, strong, p.text);
                            job.wrap.max_width = f32::INFINITY;
                            ui.add(egui::Label::new(job));
                        }
                        ui.end_row();
                    }
                });
        });
}
