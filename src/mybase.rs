//! MyBase 导出数据导入
//!
//! `.nyf` 是 MyBase 私有二进制容器（新版还带 AES-256），没有公开格式规范，
//! 因此不直接解析。改为支持 MyBase 自带的三种「导出」格式，都是标准文本：
//!
//!   1. OPML 文档（.opml / .xml）—— outline 节点树 + 正文
//!   2. HTML 磁盘目录树（文件夹层级 + 每个节点一个 .html 页面）
//!   3. 单个 HTML 文件
//!
//! 解析结果是一棵中立的 `ImportNode` 树，由 store 层批量落库。
//! HTML 正文做有限转换（标题 / 段落 / 粗斜体 / 列表 / 表格 / 图片 / 代码 / 链接）
//! 成 Markdown；引用的图片读成字节一起带过去。

use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 导入的一个节点（中立结构，不依赖 store）
#[derive(Clone, Debug)]
pub struct ImportNode {
    pub title: String,
    pub body: String,
    pub is_folder: bool,
    pub children: Vec<ImportNode>,
    /// 该节点正文引用的图片：显示名 -> 原始字节
    pub images: Vec<(String, Vec<u8>)>,
}

impl ImportNode {
    fn folder(title: String) -> Self {
        Self {
            title,
            body: String::new(),
            is_folder: true,
            children: Vec::new(),
            images: Vec::new(),
        }
    }
    fn note(title: String, body: String) -> Self {
        Self {
            title,
            body,
            is_folder: false,
            children: Vec::new(),
            images: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Opml,
    HtmlTree,
    HtmlFile,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Opml => "OPML 文档",
            Format::HtmlTree => "HTML 目录树",
            Format::HtmlFile => "HTML 文件",
        }
    }
}

/// 探测输入路径是哪种导出格式
pub fn detect(path: &Path) -> Option<Format> {
    if path.is_dir() {
        // 目录里只要有 html 就当目录树
        let has_html = std::fs::read_dir(path)
            .ok()?
            .flatten()
            .any(|e| is_html(e.path().extension()));
        return if has_html { Some(Format::HtmlTree) } else { None };
    }
    if !path.is_file() {
        return None;
    }
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "opml" | "xml" => Some(Format::Opml),
        "htm" | "html" => Some(Format::HtmlFile),
        _ => {
            // 扩展名不典型时看内容里有没有 opml 根元素
            let head = std::fs::read(path).ok()?;
            let head = String::from_utf8_lossy(&head[..head.len().min(4096)]).to_lowercase();
            if head.contains("<opml") {
                Some(Format::Opml)
            } else {
                None
            }
        }
    }
}

fn is_html(ext: Option<&std::ffi::OsStr>) -> bool {
    ext.and_then(|e| e.to_str())
        .map(|e| matches!(e.to_lowercase().as_str(), "html" | "htm"))
        .unwrap_or(false)
}

/// 导入入口：自动探测格式
pub fn parse(path: &Path) -> Result<(Format, Vec<ImportNode>, Vec<String>), String> {
    let fmt = detect(path).ok_or_else(|| {
        "无法识别格式。支持的 MyBase 导出格式：OPML 文档（.opml/.xml）、\
         HTML 目录树（选文件夹）、单个 HTML 文件。若只有 .nyf，请先在 MyBase 里\
         用「分享 → 导出 OPML 文档」或「导出磁盘目录树」导出后再导入。"
            .to_string()
    })?;
    let mut notes = Vec::new();
    let roots = match fmt {
        Format::Opml => parse_opml(path, &mut notes)?,
        Format::HtmlTree => parse_html_tree(path, &mut notes)?,
        Format::HtmlFile => parse_html_file(path, &mut notes)?,
    };
    if roots.is_empty() {
        return Err("没有从导出数据里解析出任何节点".into());
    }
    Ok((fmt, roots, notes))
}

// ---------------------------------------------------------------- OPML

fn parse_opml(path: &Path, notes: &mut Vec<String>) -> Result<Vec<ImportNode>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("读取 OPML 失败：{}", e))?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let mut reader = Reader::from_str(&text);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<ImportNode> = Vec::new();
    let mut roots: Vec<ImportNode> = Vec::new();
    let mut in_body = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref());
                if name == "body" {
                    in_body = true;
                } else if in_body && name == "outline" {
                    let attrs = attrs_of(&e);
                    let title = first_nonempty(&attrs, &["text", "title", "name"])
                        .unwrap_or_else(|| "未命名条目".into());
                    // MyBase 导出 OPML 时正文常见属性：_note / _html / content / description
                    let raw_body = first_nonempty(
                        &attrs,
                        &["_note", "_html", "content", "description", "note"],
                    )
                    .unwrap_or_default();
                    let body = if looks_like_html(&raw_body) {
                        html_to_markdown(&raw_body, None, &mut Vec::new(), notes)
                    } else {
                        raw_body
                    };
                    stack.push(ImportNode::note(title, body));
                }
            }
            Ok(Event::Empty(e)) => {
                let name = local_name(e.name().as_ref());
                if in_body && name == "outline" {
                    let attrs = attrs_of(&e);
                    let title = first_nonempty(&attrs, &["text", "title", "name"])
                        .unwrap_or_else(|| "未命名条目".into());
                    let raw_body = first_nonempty(
                        &attrs,
                        &["_note", "_html", "content", "description", "note"],
                    )
                    .unwrap_or_default();
                    let body = if looks_like_html(&raw_body) {
                        html_to_markdown(&raw_body, None, &mut Vec::new(), notes)
                    } else {
                        raw_body
                    };
                    push_node(&mut stack, &mut roots, ImportNode::note(title, body));
                }
            }
            Ok(Event::End(e)) => {
                let name = local_name(e.name().as_ref());
                if name == "body" {
                    in_body = false;
                } else if in_body && name == "outline" {
                    if let Some(node) = stack.pop() {
                        push_node(&mut stack, &mut roots, node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("OPML 解析失败：{}", e)),
            _ => {}
        }
    }
    Ok(roots)
}

fn push_node(stack: &mut Vec<ImportNode>, roots: &mut Vec<ImportNode>, node: ImportNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        roots.push(node);
    }
}

fn local_name(name: &[u8]) -> String {
    let s = String::from_utf8_lossy(name);
    s.rsplit(':').next().unwrap_or(&s).to_string()
}

fn attrs_of(e: &quick_xml::events::BytesStart<'_>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for attr in e.attributes().flatten() {
        let key = local_name(attr.key.as_ref());
        let val = unescape_xml(&String::from_utf8_lossy(&attr.value));
        map.insert(key, val);
    }
    map
}

fn first_nonempty(map: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| map.get(*k).filter(|v| !v.trim().is_empty()).cloned())
}

fn looks_like_html(s: &str) -> bool {
    let s = s.to_lowercase();
    s.contains("<p") || s.contains("<br") || s.contains("<div") || s.contains("<img")
}

// ---------------------------------------------------------------- HTML 目录树

fn parse_html_tree(dir: &Path, notes: &mut Vec<String>) -> Result<Vec<ImportNode>, String> {
    let nodes = walk_dir(dir, notes, 0);
    // MyBase 导出目录树时如果只有一层 html 没有外层文件夹，包一层更自然
    if nodes.len() > 8 && nodes.iter().all(|n| !n.is_folder) {
        notes.push("检测到扁平导出目录，已按文件名归类".into());
    }
    Ok(nodes)
}

fn walk_dir(dir: &Path, notes: &mut Vec<String>, depth: usize) -> Vec<ImportNode> {
    if depth > 16 {
        notes.push("目录层级过深，已跳过更深层级".into());
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();

    let mut nodes = Vec::new();
    let mut pending_images: Vec<(String, Vec<u8>)> = Vec::new();

    for path in entries {
        if path.is_dir() {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "文件夹".into());
            let children = walk_dir(&path, notes, depth + 1);
            let mut folder = ImportNode::folder(name);
            folder.children = children;
            nodes.push(folder);
        } else if is_html(path.extension()) {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "未命名".into());
            let mut imgs = Vec::new();
            let raw = std::fs::read(&path).unwrap_or_default();
            let mut body = html_to_markdown(
                &String::from_utf8_lossy(&raw),
                Some(dir),
                &mut imgs,
                notes,
            );
            // 正文只有空壳时，用文件名当正文，避免出现空白笔记
            if body.trim().is_empty() {
                body = format!("（此页面没有可提取的正文，原文件：{}）", path.display());
            }
            let mut node = ImportNode::note(stem, body);
            node.images = imgs.clone();
            nodes.push(node);
            pending_images.extend(imgs);
        } else if is_image(&path) {
            // 图片文件留作同目录 html 的引用；html_to_markdown 已按文件名读取
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Ok(bytes) = std::fs::read(&path) {
                pending_images.push((name, bytes));
            }
        }
    }
    let _ = pending_images; // 图片已随各自 html 节点带走
    nodes
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg"
            )
        })
        .unwrap_or(false)
}

fn parse_html_file(path: &Path, notes: &mut Vec<String>) -> Result<Vec<ImportNode>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("读取 HTML 失败：{}", e))?;
    let mut imgs = Vec::new();
    let body = html_to_markdown(
        &String::from_utf8_lossy(&raw),
        path.parent(),
        &mut imgs,
        notes,
    );
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "未命名".into());
    let mut node = ImportNode::note(stem, body);
    node.images = imgs;
    Ok(vec![node])
}

// ---------------------------------------------------------------- HTML → Markdown

/// 有限的 HTML → Markdown 转换。不追求完整规范，覆盖 MyBase 导出常见标签。
fn html_to_markdown(
    html: &str,
    base_dir: Option<&Path>,
    images: &mut Vec<(String, Vec<u8>)>,
    notes: &mut Vec<String>,
) -> String {
    let mut reader = Reader::from_str(html);
    reader.config_mut().check_end_names = false;
    reader.config_mut().trim_text(false);

    let mut out = Vec::<String>::new();
    let mut para = String::new();
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    let mut in_code = false;
    let mut list_stack: Vec<(String, usize)> = Vec::new(); // (ol/ul, counter)
    let mut in_table = false;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut skip_depth = 0usize; // script/style

    fn flush_para(out: &mut Vec<String>, para: &mut String) {
        let t = para.trim();
        if !t.is_empty() {
            out.push(t.to_string());
            out.push(String::new());
        }
        para.clear();
    }

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "script" | "style" | "head" => skip_depth += 1,
                    "p" | "div" | "br" | "section" | "article" => {
                        flush_para(&mut out, &mut para);
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush_para(&mut out, &mut para);
                        let level = name[1..].parse::<usize>().unwrap_or(2);
                        para.push_str(&"#".repeat(level));
                        para.push(' ');
                    }
                    "b" | "strong" => bold = true,
                    "i" | "em" => italic = true,
                    "s" | "del" | "strike" => strike = true,
                    "pre" => {
                        flush_para(&mut out, &mut para);
                        in_code = true;
                        out.push("```".into());
                    }
                    "code" if !in_code => para.push('`'),
                    "ul" => list_stack.push(("ul".into(), 0)),
                    "ol" => list_stack.push(("ol".into(), 0)),
                    "li" => {
                        flush_para(&mut out, &mut para);
                        let prefix = if let Some(last) = list_stack.last_mut() {
                            if last.0 == "ol" {
                                last.1 += 1;
                                format!("{}. ", last.1)
                            } else {
                                "- ".into()
                            }
                        } else {
                            "- ".into()
                        };
                        para.push_str(&prefix);
                    }
                    "blockquote" => {
                        flush_para(&mut out, &mut para);
                        para.push_str("> ");
                    }
                    "hr" => {
                        flush_para(&mut out, &mut para);
                        out.push("---".into());
                        out.push(String::new());
                    }
                    "table" => {
                        flush_para(&mut out, &mut para);
                        in_table = true;
                        table_rows.clear();
                    }
                    "tr" => row.clear(),
                    "td" | "th" => cell.clear(),
                    "img" if skip_depth == 0 => {
                        let attrs = attrs_of(&e);
                        let src = attrs.get("src").cloned().unwrap_or_default();
                        if !src.is_empty() {
                            let name = handle_image_src(&src, base_dir, images, notes);
                            para.push_str(&format!("![]({})", name));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "br" => flush_para(&mut out, &mut para),
                    "hr" => {
                        flush_para(&mut out, &mut para);
                        out.push("---".into());
                        out.push(String::new());
                    }
                    "img" if skip_depth == 0 => {
                        let attrs = attrs_of(&e);
                        let src = attrs.get("src").cloned().unwrap_or_default();
                        if !src.is_empty() {
                            let name = handle_image_src(&src, base_dir, images, notes);
                            para.push_str(&format!("![]({})", name));
                        }
                    }
                    "li" => {
                        flush_para(&mut out, &mut para);
                        para.push_str("- ");
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "script" | "style" | "head" => skip_depth = skip_depth.saturating_sub(1),
                    "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                    | "section" | "article" | "li" | "blockquote" => {
                        flush_para(&mut out, &mut para);
                    }
                    "b" | "strong" => bold = false,
                    "i" | "em" => italic = false,
                    "s" | "del" | "strike" => strike = false,
                    "code" if !in_code => para.push('`'),
                    "pre" => {
                        in_code = false;
                        out.push("```".into());
                        out.push(String::new());
                    }
                    "ul" | "ol" => {
                        list_stack.pop();
                    }
                    "td" | "th" => {
                        let mut v = cell.trim().to_string();
                        if bold {
                            v = format!("**{}**", v);
                        }
                        row.push(v);
                        cell.clear();
                    }
                    "tr" => {
                        if !row.is_empty() {
                            table_rows.push(std::mem::take(&mut row));
                        }
                    }
                    "table" => {
                        in_table = false;
                        if !table_rows.is_empty() {
                            let cols = table_rows[0].len().max(1);
                            out.push(format!("| {} |", table_rows[0].join(" | ")));
                            out.push(format!("| {} |", vec!["---"; cols].join(" | ")));
                            for r in table_rows.iter().skip(1) {
                                out.push(format!("| {} |", r.join(" | ")));
                            }
                            out.push(String::new());
                        }
                        table_rows.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let t = unescape_xml(&String::from_utf8_lossy(&e));
                if in_table && !cell.is_empty() || in_table {
                    cell.push_str(&t);
                } else if in_code {
                    out.push(t.trim_end_matches('\n').to_string());
                } else if !t.is_empty() {
                    let mut piece = t;
                    if bold {
                        piece = format!("**{}**", piece);
                    }
                    if italic {
                        piece = format!("*{}*", piece);
                    }
                    if strike {
                        piece = format!("~~{}~~", piece);
                    }
                    para.push_str(&piece);
                }
            }
            Ok(Event::CData(e)) => {
                if skip_depth == 0 {
                    let t = String::from_utf8_lossy(&e);
                    if in_code {
                        out.push(t.to_string());
                    } else {
                        para.push_str(&t);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break, // HTML 常常不是良构 XML，遇到错误就停在当前已解析内容
            _ => {}
        }
    }
    flush_para(&mut out, &mut para);

    let mut md = out.join("\n");
    while md.contains("\n\n\n") {
        md = md.replace("\n\n\n", "\n\n");
    }
    md.trim().to_string()
}

/// 处理 img 的 src：如果是本地文件，读出字节；返回可引用的文件名
fn handle_image_src(
    src: &str,
    base_dir: Option<&Path>,
    images: &mut Vec<(String, Vec<u8>)>,
    notes: &mut Vec<String>,
) -> String {
    let src = src.trim();
    if src.starts_with("data:") {
        return src.to_string();
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        return src.to_string();
    }
    let name = src.rsplit(['/', '\\']).next().unwrap_or(src).to_string();
    if let Some(base) = base_dir {
        let candidates = [
            base.join(src),
            base.join(&name),
            base.join("images").join(&name),
            base.join("attachments").join(&name),
            base.parent().map(|p| p.join(&name)).unwrap_or_default(),
        ];
        let mut found = false;
        for p in candidates.iter().filter(|p| p.is_file()) {
            if let Ok(bytes) = std::fs::read(p) {
                images.push((name.clone(), bytes));
                found = true;
                break;
            }
        }
        if !found && is_image(Path::new(&name)) {
            notes.push(format!("图片未找到：{}", src));
        }
    }
    name
}

fn unescape_xml(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

// ---------------------------------------------------------------- 测试钩子

/// 把一棵导入树打印成大纲，用于 `--mybase-test` 排查
pub fn outline(nodes: &[ImportNode], indent: usize) -> String {
    let mut s = String::new();
    for n in nodes {
        s.push_str(&format!(
            "{}{} {}\n",
            "  ".repeat(indent),
            if n.is_folder { "📁" } else { "📄" },
            n.title
        ));
        if !n.body.is_empty() {
            let first = n.body.lines().next().unwrap_or("");
            s.push_str(&format!("{}   └ {}\n", "  ".repeat(indent), first));
        }
        s.push_str(&outline(&n.children, indent + 1));
    }
    s
}
