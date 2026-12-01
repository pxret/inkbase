//! Word (.docx) 导入
//!
//! `.docx` 本质上是一个 zip，里面是 OOXML：
//!   word/document.xml        正文
//!   word/styles.xml          样式表（判断"标题 1"这类段落级别）
//!   word/_rels/document.xml.rels  图片等资源的 rId 映射
//!   word/media/*             图片原始字节
//!
//! 这里直接把正文转成 Markdown，图片抽出来交给调用方存成附件。
//! 不做完整 OOXML 支持，只覆盖日常文档会用到的：标题、粗斜体、删除线、
//! 列表、引用式缩进、表格、图片、分页。

use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;
use std::io::{Cursor, Read};

/// 导入结果
pub struct ImportedDoc {
    /// 建议的笔记标题（优先取第一个标题，否则用文件名）
    pub title: String,
    /// 转换后的 Markdown 正文
    pub markdown: String,
    /// 图片：文件名 -> 原始字节
    pub images: Vec<(String, Vec<u8>)>,
    /// 转换过程中的提示（例如跳过了什么）
    pub notes: Vec<String>,
}

struct Ctx {
    out: Vec<String>,
    /// 当前段落已累积的文本
    para: String,
    /// 当前段落里的图片文件名
    para_images: Vec<String>,
    /// 当前 run 的文本
    run: String,
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    /// 段落样式 id
    p_style: String,
    /// 段落大纲级别（0 起）
    outline: Option<u8>,
    /// 是否列表项
    list: bool,
    list_level: u8,
    /// 是否引用（缩进）
    quote: bool,
    /// 是否正在读 <w:t>
    in_text: bool,
    /// 是否在 <w:rPr> 里（避免把样式定义里的 w:b 当成正文）
    in_rpr: bool,
    /// 表格状态
    in_tbl: bool,
    rows: Vec<Vec<String>>,
    cur_row: Vec<String>,
    cur_cell: String,
    in_cell: bool,
    /// 第一个标题文本
    first_heading: Option<String>,
    /// 用到的图片（按 rels 里的目标名）
    used_images: Vec<String>,
    rels: HashMap<String, String>,
    styles: HashMap<String, String>,
    /// 样式 id -> 该样式自带的编号 id（Word 常把项目符号定义在样式里）
    style_num: HashMap<String, String>,
    /// 编号 id -> 编号格式（取第 0 级的 numFmt，bullet 表示无序）
    numbering: HashMap<String, String>,
    /// 当前段落的编号 id
    num_id: String,
    /// 有序列表的连续计数
    list_counter: u32,
    /// 上一行是否是列表项（用于在列表结束后补空行）
    last_list: bool,
    notes: Vec<String>,
}

/// 解析 .docx 字节流
pub fn convert(bytes: &[u8], file_stem: &str) -> Result<ImportedDoc, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("不是有效的 .docx 文件（{}）", e))?;

    let rels = read_rels(&mut zip);
    let (styles, style_num) = read_styles(&mut zip);
    let numbering = read_numbering(&mut zip);
    let doc = read_entry(&mut zip, "word/document.xml").map_err(|_| {
        "这个文件里没有 word/document.xml，可能是旧版 .doc 或已损坏。\
         请在 Word/WPS 里「另存为 .docx」后再导入。"
            .to_string()
    })?;

    let mut ctx = Ctx {
        out: Vec::new(),
        para: String::new(),
        para_images: Vec::new(),
        run: String::new(),
        bold: false,
        italic: false,
        strike: false,
        underline: false,
        p_style: String::new(),
        outline: None,
        list: false,
        list_level: 0,
        quote: false,
        in_text: false,
        in_rpr: false,
        in_tbl: false,
        rows: Vec::new(),
        cur_row: Vec::new(),
        cur_cell: String::new(),
        in_cell: false,
        first_heading: None,
        used_images: Vec::new(),
        rels,
        styles,
        style_num,
        numbering,
        num_id: String::new(),
        list_counter: 0,
        last_list: false,
        notes: Vec::new(),
    };

    parse_document(&doc, &mut ctx)?;

    // 把用到的图片读出来
    let mut images: Vec<(String, Vec<u8>)> = Vec::new();
    for target in ctx.used_images.clone() {
        let entry = format!("word/{}", target);
        let name = target.rsplit('/').next().unwrap_or("image").to_string();
        if images.iter().any(|(n, _)| n == &name) {
            continue;
        }
        match read_entry(&mut zip, &entry) {
            Ok(data) => images.push((name, data)),
            Err(_) => ctx.notes.push(format!("图片 {} 读取失败，已跳过", target)),
        }
    }

    let mut markdown = ctx.out.join("\n");
    while markdown.contains("\n\n\n") {
        markdown = markdown.replace("\n\n\n", "\n\n");
    }
    let markdown = markdown.trim().to_string();

    let title = ctx
        .first_heading
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| file_stem.to_string());

    Ok(ImportedDoc {
        title,
        markdown,
        images,
        notes: ctx.notes,
    })
}

fn read_entry<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<Vec<u8>, String> {
    let mut f = zip.by_name(name).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// rId -> media/image1.png
fn read_rels<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(data) = read_entry(zip, "word/_rels/document.xml.rels") else {
        return map;
    };
    let mut reader = Reader::from_reader(&data[..]);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if e.name().as_ref() == b"Relationship" {
                    let id = attr_val(&e, b"Id");
                    let target = attr_val(&e, b"Target");
                    if !id.is_empty() && !target.is_empty() {
                        let t = target.trim_start_matches("../").to_string();
                        map.insert(id, t);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

/// styleId -> 小写样式名；以及 styleId -> 样式自带编号 id
fn read_styles<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> (HashMap<String, String>, HashMap<String, String>) {
    let mut names = HashMap::new();
    let mut nums = HashMap::new();
    let Ok(data) = read_entry(zip, "word/styles.xml") else {
        return (names, nums);
    };
    let mut reader = Reader::from_reader(&data[..]);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut cur_id = String::new();
    let mut cur_name = String::new();
    let mut cur_num = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.name().as_ref() {
                b"w:style" => {
                    cur_id = attr_val(&e, b"w:styleId");
                    cur_name.clear();
                    cur_num.clear();
                }
                b"w:name" => cur_name = attr_val(&e, b"w:val").to_lowercase(),
                b"w:numId" => {
                    let v = attr_val(&e, b"w:val");
                    if !v.is_empty() && v != "0" {
                        cur_num = v;
                    }
                }
                _ => {}
            },
            Ok(Event::End(e)) => {
                if e.name().as_ref() == b"w:style" && !cur_id.is_empty() {
                    names.insert(cur_id.clone(), cur_name.clone());
                    if !cur_num.is_empty() {
                        nums.insert(cur_id.clone(), cur_num.clone());
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (names, nums)
}

/// 编号 id -> 编号格式（取第 0 级的 numFmt，bullet 表示无序）
fn read_numbering<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(data) = read_entry(zip, "word/numbering.xml") else {
        return out;
    };
    let mut reader = Reader::from_reader(&data[..]);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut abstract_fmt: HashMap<String, String> = HashMap::new();
    let mut num_to_abs: HashMap<String, String> = HashMap::new();

    let mut cur_abs = String::new();
    let mut cur_lvl: Option<u32> = None;
    let mut cur_fmt = String::new();
    let mut cur_num = String::new();

    loop {
        let ev = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        match ev {
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                b"w:abstractNum" => {
                    cur_abs = attr_val(&e, b"w:abstractNumId");
                    cur_fmt.clear();
                }
                b"w:lvl" => cur_lvl = attr_val(&e, b"w:ilvl").parse().ok(),
                b"w:numFmt" => {
                    if cur_lvl == Some(0) {
                        cur_fmt = attr_val(&e, b"w:val");
                    }
                }
                b"w:num" => cur_num = attr_val(&e, b"w:numId"),
                b"w:abstractNumId" => {
                    if !cur_num.is_empty() {
                        let v = attr_val(&e, b"w:val");
                        if !v.is_empty() {
                            num_to_abs.insert(cur_num.clone(), v);
                        }
                    }
                }
                _ => {}
            },
            Event::End(e) => {
                if e.name().as_ref() == b"w:abstractNum"
                    && !cur_abs.is_empty()
                    && !cur_fmt.is_empty()
                {
                    abstract_fmt.insert(cur_abs.clone(), cur_fmt.clone());
                } else if e.name().as_ref() == b"w:lvl" {
                    cur_lvl = None;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    for (num_id, abs_id) in num_to_abs {
        if let Some(fmt) = abstract_fmt.get(&abs_id) {
            out.insert(num_id, fmt.clone());
        }
    }
    out
}

/// 读取元素上某个属性的值
fn attr_val(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> String {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == key {
            return a.unescape_value().unwrap_or_default().to_string();
        }
    }
    String::new()
}

fn parse_document(data: &[u8], c: &mut Ctx) -> Result<(), String> {
    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("解析 document.xml 失败：{}", e))?;
        match ev {
            Event::Start(e) => on_start(&e, c),
            Event::Empty(e) => {
                // 空元素也要走一遍开始逻辑（<w:br/>、<w:tab/>、<w:b/> 等）
                on_start(&e, c);
                if let Some(name) = empty_end_hint(e.name().as_ref()) {
                    on_end(name, c);
                }
            }
            Event::End(e) => on_end(e.name().as_ref(), c),
            Event::Text(t) => {
                if c.in_text {
                    let s = t.unescape().unwrap_or_default().to_string();
                    c.run.push_str(&s);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// 空元素里需要"成对"处理的标签：立即触发一次结束逻辑
fn empty_end_hint(name: &[u8]) -> Option<&'static [u8]> {
    match name {
        b"w:p" => Some(b"w:p"),
        b"w:r" => Some(b"w:r"),
        b"w:tbl" => Some(b"w:tbl"),
        b"w:tr" => Some(b"w:tr"),
        b"w:tc" => Some(b"w:tc"),
        _ => None,
    }
}

fn on_start(e: &quick_xml::events::BytesStart<'_>, c: &mut Ctx) {
    match e.name().as_ref() {
        b"w:p" => {
            c.para.clear();
            c.para_images.clear();
            c.p_style.clear();
            c.outline = None;
            c.list = false;
            c.list_level = 0;
            c.num_id.clear();
            c.quote = false;
        }
        b"w:pPr" => {}
        b"w:pStyle" => {
            for a in e.attributes().flatten() {
                if a.key.as_ref() == b"w:val" {
                    c.p_style = a.unescape_value().unwrap_or_default().to_string();
                }
            }
        }
        b"w:outlineLvl" => {
            for a in e.attributes().flatten() {
                if a.key.as_ref() == b"w:val" {
                    c.outline = a.unescape_value().unwrap_or_default().parse().ok();
                }
            }
        }
        b"w:numPr" => c.list = true,
        b"w:numId" => {
            for a in e.attributes().flatten() {
                if a.key.as_ref() == b"w:val" {
                    let v = a.unescape_value().unwrap_or_default().to_string();
                    if v != "0" {
                        c.num_id = v;
                    }
                }
            }
        }
        b"w:ilvl" => {
            for a in e.attributes().flatten() {
                if a.key.as_ref() == b"w:val" {
                    c.list_level = a.unescape_value().unwrap_or_default().parse().unwrap_or(0);
                }
            }
        }
        b"w:ind" => {
            // 左缩进较大时按引用处理
            for a in e.attributes().flatten() {
                if a.key.as_ref() == b"w:left" || a.key.as_ref() == b"w:start" {
                    if let Ok(v) = a.unescape_value().unwrap_or_default().parse::<i32>() {
                        if v >= 400 {
                            c.quote = true;
                        }
                    }
                }
            }
        }
        b"w:rPr" => c.in_rpr = true,
        b"w:r" => {
            c.run.clear();
            c.bold = false;
            c.italic = false;
            c.strike = false;
            c.underline = false;
        }
        b"w:b" => {
            if c.in_rpr {
                c.bold = attr_off(e) != Some(true);
            }
        }
        b"w:i" => {
            if c.in_rpr {
                c.italic = attr_off(e) != Some(true);
            }
        }
        b"w:strike" => {
            if c.in_rpr {
                c.strike = attr_off(e) != Some(true);
            }
        }
        b"w:u" => {
            if c.in_rpr {
                c.underline = true;
            }
        }
        b"w:t" => c.in_text = true,
        b"w:br" | b"w:cr" => c.run.push(' '),
        b"w:tab" => c.run.push(' '),
        b"w:drawing" | b"w:pict" => {}
        b"a:blip" | b"v:imagedata" => {
            for a in e.attributes().flatten() {
                let key = a.key.as_ref();
                if key == b"r:embed" || key == b"r:id" || key == b"r:href" {
                    let rid = a.unescape_value().unwrap_or_default().to_string();
                    if let Some(target) = c.rels.get(&rid).cloned() {
                        if !c.used_images.contains(&target) {
                            c.used_images.push(target.clone());
                        }
                        let name = target.rsplit('/').next().unwrap_or("image").to_string();
                        if !c.para_images.contains(&name) {
                            c.para_images.push(name);
                        }
                    }
                }
            }
        }
        b"w:tbl" => {
            c.in_tbl = true;
            c.rows.clear();
        }
        b"w:tr" => c.cur_row.clear(),
        b"w:tc" => {
            c.cur_cell.clear();
            c.in_cell = true;
        }
        _ => {}
    }
}

/// w:b 这类开关标签带 w:val="0"/"false" 表示关闭
fn attr_off(e: &quick_xml::events::BytesStart<'_>) -> Option<bool> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == b"w:val" {
            let v = a.unescape_value().unwrap_or_default().to_string();
            return Some(v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"));
        }
    }
    None
}

fn on_end(name: &[u8], c: &mut Ctx) {
    match name {
        b"w:rPr" => c.in_rpr = false,
        b"w:t" => c.in_text = false,
        b"w:r" => {
            let text = std::mem::take(&mut c.run);
            if text.is_empty() {
                return;
            }
            let mut s = text;
            if c.strike {
                s = format!("~~{}~~", s);
            }
            if c.italic && c.bold {
                s = format!("***{}***", s);
            } else if c.bold {
                s = format!("**{}**", s);
            } else if c.italic {
                s = format!("*{}*", s);
            }
            if c.underline {
                // Markdown 没有下划线，用 HTML 标签兜底
                s = format!("<u>{}</u>", s);
            }
            c.para.push_str(&s);
        }
        b"w:p" => flush_paragraph(c),
        b"w:tc" => {
            c.in_cell = false;
            let cell = c.cur_cell.trim().to_string();
            c.cur_row.push(cell);
        }
        b"w:tr" => {
            let row = std::mem::take(&mut c.cur_row);
            if !row.is_empty() {
                c.rows.push(row);
            }
        }
        b"w:tbl" => {
            flush_table(c);
            c.in_tbl = false;
        }
        _ => {}
    }
}

fn heading_level(c: &Ctx) -> Option<u8> {
    // 1) 优先用大纲级别
    if let Some(l) = c.outline {
        if l < 6 {
            return Some(l + 1);
        }
    }
    let style = c.p_style.to_lowercase();
    if style.is_empty() {
        return None;
    }
    // 2) 样式名（中文 Word 里 styleId 常常就是 "1" "2"，必须查样式表）
    let name = c.styles.get(&c.p_style).cloned().unwrap_or(style.clone());
    for key in ["heading", "标题", "title"] {
        if name.contains(key) {
            if let Some(d) = name.chars().find(|ch| ch.is_ascii_digit()) {
                return d.to_digit(10).map(|v| v.clamp(1, 6) as u8);
            }
            return Some(1);
        }
    }
    // 3) styleId 形如 Heading2 / 2
    if let Some(d) = style.chars().rev().find(|ch| ch.is_ascii_digit()) {
        if style.starts_with("heading") || style.chars().all(|ch| ch.is_ascii_digit()) {
            return d.to_digit(10).map(|v| v.clamp(1, 6) as u8);
        }
    }
    None
}

fn flush_paragraph(c: &mut Ctx) {
    let text = c.para.trim().to_string();
    let images = std::mem::take(&mut c.para_images);
    let style_name = c.styles.get(&c.p_style).cloned().unwrap_or_default();

    // 列表判定：段落自带 numPr，或样式本身带编号（Word 常把项目符号定义在样式里）
    let num_id = if !c.num_id.is_empty() {
        c.num_id.clone()
    } else {
        c.style_num.get(&c.p_style).cloned().unwrap_or_default()
    };
    let is_list = c.list
        || !num_id.is_empty()
        || style_name.contains("list")
        || style_name.contains("列表")
        || style_name.contains("项目符号");
    let ordered = if !num_id.is_empty() {
        c.numbering
            .get(&num_id)
            .map(|f| f != "bullet" && f != "none")
            .unwrap_or(false)
    } else {
        style_name.contains("number") || style_name.contains("编号")
    };

    let mut line = text.clone();
    let mut bulleted = false;

    if !line.is_empty() {
        if let Some(lv) = heading_level(c) {
            if c.first_heading.is_none() {
                c.first_heading = Some(line.clone());
            }
            line = format!("{} {}", "#".repeat(lv as usize), line);
            c.list_counter = 0;
        } else if is_list {
            bulleted = true;
            let indent = "  ".repeat(c.list_level as usize);
            if ordered {
                c.list_counter += 1;
                line = format!("{}{}. {}", indent, c.list_counter, line);
            } else {
                c.list_counter = 0;
                line = format!("{}- {}", indent, line);
            }
        } else {
            c.list_counter = 0;
            if c.quote {
                line = format!("> {}", line);
            }
        }
    }

    // 单元格内只累积文本
    if c.in_cell {
        if !line.is_empty() {
            if !c.cur_cell.is_empty() {
                c.cur_cell.push(' ');
            }
            c.cur_cell.push_str(&line);
        }
        c.para.clear();
        return;
    }

    if !line.is_empty() {
        // 列表结束后紧跟标题/正文时，必须先断开列表，否则 Markdown 会把它们吞进列表项
        if !bulleted && c.last_list {
            c.out.push(String::new());
        }
        c.out.push(line);
        // 列表项之间不留空行，其余段落之间留空行
        if !bulleted {
            c.out.push(String::new());
        }
        c.last_list = bulleted;
    }
    for img in images {
        c.out.push(format!("〔图片 {} 已存为附件〕", img));
        c.out.push(String::new());
    }
    c.para.clear();
}

fn flush_table(c: &mut Ctx) {
    if c.rows.is_empty() {
        return;
    }
    let cols = c.rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    if c.last_list {
        c.out.push(String::new());
        c.last_list = false;
    }
    let mut lines = Vec::new();
    for (i, row) in c.rows.iter().enumerate() {
        let mut cells: Vec<String> = Vec::new();
        for j in 0..cols {
            let cell = row.get(j).cloned().unwrap_or_default();
            cells.push(cell.replace('|', "\\|").replace('\n', " "));
        }
        lines.push(format!("| {} |", cells.join(" | ")));
        if i == 0 {
            lines.push(format!("|{}|", vec![" --- "; cols].join("|")));
        }
    }
    c.out.push(lines.join("\n"));
    c.out.push(String::new());
    c.rows.clear();
}
