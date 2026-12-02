//! 主界面

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui;
use egui::{Align2, Color32, FontFamily, FontId, RichText};

use crate::crypto;
use crate::md;
use crate::picker::{home_dir, PickMode, Picker, PickerEvent, Purpose};
use crate::store::{fmt_time, human_size, Kind, Library, Node};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Edit,
    Split,
    Preview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TreeMode {
    Outline,
    Timeline,
}

enum Dialog {
    About,
    Shortcuts,
    Purge(u64),
    /// 打开加密库时输入密码
    Unlock {
        path: PathBuf,
        pwd: String,
        err: Option<String>,
        size: u64,
    },
    /// 压缩整理 / 统计
    Maintain {
        clear_trash: bool,
        drop_orphans: bool,
        report: Option<String>,
    },
    /// 设置 / 修改 / 取消密码
    Password {
        mode: PwMode,
        old: String,
        p1: String,
        p2: String,
        err: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PwMode {
    Set,
    Change,
    Remove,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Config {
    #[serde(default)]
    last_library: Option<String>,
    #[serde(default)]
    dark: bool,
    #[serde(default = "default_zoom")]
    zoom: f32,
}

fn default_zoom() -> f32 {
    1.0
}

impl Default for Config {
    fn default() -> Self {
        Self {
            last_library: None,
            dark: false,
            zoom: 1.0,
        }
    }
}

fn config_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("inkbase");
        }
    }
    home_dir().join(".config").join("inkbase")
}

impl Config {
    fn load() -> Self {
        let p = config_dir().join("config.json");
        std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(dir.join("config.json"), json);
        }
    }
}

struct Row {
    id: u64,
    depth: usize,
    has_children: bool,
    kind: Kind,
    title: String,
    starred: bool,
    attachments: usize,
}

enum Act {
    Select(u64),
    Toggle(u64),
    NewNote(Option<u64>),
    NewFolder(Option<u64>),
    Rename(u64),
    Trash(u64),
    Star(u64),
    Up(u64),
    Down(u64),
    Indent(u64),
    Outdent(u64),
    Restore(u64),
    Purge(u64),
    Attach(u64),
    Open(u64),
}

pub struct InkApp {
    lib: Option<Library>,
    lib_error: Option<String>,
    selected: Option<u64>,
    draft: String,
    draft_of: Option<u64>,
    dirty: bool,
    last_change: f64,
    view: ViewMode,
    tree_mode: TreeMode,
    expanded: HashSet<u64>,
    query: String,
    hits: Vec<(u64, String, String)>,
    last_query: String,
    /// 当前标签筛选（None 表示不过滤，Some("") 表示只看有标签的）
    tag_filter: Option<String>,
    /// 编辑器里正在输入的待添加标签
    tag_input: String,
    renaming: Option<(u64, String)>,
    /// 只在进入重命名的第一帧把焦点交给输入框，之后不能再每帧抢焦点，
    /// 否则 egui 的 lost_focus() 永远不会触发，按 Enter 也提交不了。
    rename_focus_pending: bool,
    title_buf: String,
    dialog: Option<Dialog>,
    picker: Option<Picker>,
    picker_purpose: Option<Purpose>,
    status: String,
    status_at: f64,
    config: Config,
    strong: FontFamily,
    sel_range: Option<(usize, usize)>,
    editor_id: egui::Id,
    pending_import_parent: Option<u64>,
    pending_blob: Option<u64>,
    font_warning: Option<String>,
}

impl InkApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = Config::load();
        let (strong, warning) = setup_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, config.dark);
        cc.egui_ctx.set_zoom_factor(config.zoom.clamp(0.7, 2.0));

        let mut app = Self {
            lib: None,
            lib_error: None,
            selected: None,
            draft: String::new(),
            draft_of: None,
            dirty: false,
            last_change: 0.0,
            view: ViewMode::Split,
            tree_mode: TreeMode::Outline,
            expanded: HashSet::new(),
            query: String::new(),
            hits: Vec::new(),
            last_query: String::new(),
            tag_filter: None,
            tag_input: String::new(),
            renaming: None,
            rename_focus_pending: false,
            title_buf: String::new(),
            dialog: None,
            picker: None,
            picker_purpose: None,
            status: String::new(),
            status_at: 0.0,
            config,
            strong,
            sel_range: None,
            editor_id: egui::Id::new("inkbase-editor"),
            pending_import_parent: None,
            pending_blob: None,
            font_warning: warning,
        };

        // 命令行带 --demo 时直接打开（或创建）演示库，方便试用
        if std::env::args().any(|a| a == "--demo") {
            app.create_demo_library();
        } else if let Some(path) = app.config.last_library.clone() {
            if std::path::Path::new(&path).exists() {
                app.open_library(PathBuf::from(path));
            }
        }

        // 自动化/排错入口：设置 INKBASE_IMPORT_DOCX 环境变量后，启动即导入该 Word 文档
        if let Ok(p) = std::env::var("INKBASE_IMPORT_DOCX") {
            if !p.trim().is_empty() {
                let parent = app.root_for_new();
                app.import_docx(&PathBuf::from(p), parent);
            }
        }
        app
    }

    fn open_library(&mut self, path: PathBuf) {
        // 加密库先弹解锁框，不直接读取
        if let Ok(probe) = Library::probe(&path) {
            if probe.encrypted {
                self.dialog = Some(Dialog::Unlock {
                    path,
                    pwd: String::new(),
                    err: None,
                    size: probe.file_bytes,
                });
                return;
            }
        }
        self.open_library_direct(path, None);
    }

    fn open_library_direct(&mut self, path: PathBuf, password: Option<&str>) {
        self.flush();
        match Library::open_with_password(&path, password) {
            Ok(lib) => {
                let first = lib
                    .nodes
                    .values()
                    .filter(|n| n.is_note() && !n.deleted)
                    .min_by_key(|n| n.updated)
                    .map(|n| n.id);
                let notes = lib.count_notes();
                let locked = lib.is_encrypted();
                self.lib = Some(lib);
                self.lib_error = None;
                self.config.last_library = Some(path.to_string_lossy().to_string());
                self.config.save();
                self.expanded.clear();
                self.selected = None;
                self.draft.clear();
                self.draft_of = None;
                self.set_status(&format!(
                    "已打开知识库，共 {} 条笔记{}",
                    notes,
                    if locked { "（已加密）" } else { "" }
                ));
                if let Some(id) = first {
                    self.select(id);
                }
            }
            Err(e) if e == crate::store::NEED_PASSWORD => {
                self.dialog = Some(Dialog::Unlock {
                    path,
                    pwd: String::new(),
                    err: None,
                    size: 0,
                });
            }
            Err(e) => {
                self.lib_error = Some(format!("打开失败：{}", e));
            }
        }
    }

    fn set_status(&mut self, msg: &str) {
        self.status = msg.to_string();
        self.status_at = 0.0;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        if let (Some(lib), Some(id)) = (self.lib.as_mut(), self.draft_of) {
            if let Err(e) = lib.save_body(id, &self.draft) {
                self.lib_error = Some(format!("保存失败：{}", e));
            }
        }
        self.dirty = false;
    }

    fn select(&mut self, id: u64) {
        if self.selected == Some(id) {
            return;
        }
        self.flush();
        self.selected = Some(id);
        self.sel_range = None;
        let loaded = self
            .lib
            .as_ref()
            .and_then(|l| l.nodes.get(&id))
            .map(|n| (n.body.clone(), n.title.clone()));
        if let Some((body, title)) = loaded {
            self.draft = body;
            self.title_buf = title;
            self.draft_of = Some(id);
            self.dirty = false;
            self.expand_to(id);
        }
    }

    fn expand_to(&mut self, id: u64) {
        if let Some(lib) = &self.lib {
            let mut cur = lib.nodes.get(&id).and_then(|n| n.parent);
            while let Some(p) = cur {
                self.expanded.insert(p);
                cur = lib.nodes.get(&p).and_then(|n| n.parent);
            }
        }
    }

    fn build_rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        if let Some(lib) = &self.lib {
            self.walk(None, 0, &mut out, lib);
        }
        out
    }

    fn walk(&self, parent: Option<u64>, depth: usize, out: &mut Vec<Row>, lib: &Library) {
        for id in lib.children(parent) {
            if let Some(node) = lib.nodes.get(&id) {
                let has_children = !lib.children(Some(id)).is_empty();
                out.push(Row {
                    id,
                    depth,
                    has_children,
                    kind: node.kind,
                    title: node.title.clone(),
                    starred: node.starred,
                    attachments: node.attachments.len(),
                });
                if has_children && self.expanded.contains(&id) {
                    self.walk(Some(id), depth + 1, out, lib);
                }
            }
        }
    }

    fn current_node(&self) -> Option<&Node> {
        let lib = self.lib.as_ref()?;
        lib.nodes.get(&self.selected?)
    }

    fn apply(&mut self, act: Act, ctx: &egui::Context) {
        let _ = ctx;
        match act {
            Act::Select(id) => self.select(id),
            Act::Toggle(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Act::NewNote(parent) => {
                self.flush();
                if let Some(lib) = self.lib.as_mut() {
                    match lib.create_node(parent, Kind::Note, "新建笔记") {
                        Ok(id) => {
                            if let Some(p) = parent {
                                self.expanded.insert(p);
                            }
                            self.selected = None;
                            self.select(id);
                            self.renaming = Some((id, "新建笔记".to_string()));
                            self.rename_focus_pending = true;
                            self.set_status("已新建笔记");
                        }
                        Err(e) => self.lib_error = Some(e),
                    }
                }
            }
            Act::NewFolder(parent) => {
                self.flush();
                if let Some(lib) = self.lib.as_mut() {
                    match lib.create_node(parent, Kind::Folder, "新建文件夹") {
                        Ok(id) => {
                            if let Some(p) = parent {
                                self.expanded.insert(p);
                            }
                            self.expanded.insert(id);
                            self.renaming = Some((id, "新建文件夹".to_string()));
                            self.rename_focus_pending = true;
                            self.set_status("已新建文件夹");
                        }
                        Err(e) => self.lib_error = Some(e),
                    }
                }
            }
            Act::Rename(id) => {
                if let Some(lib) = &self.lib {
                    if let Some(n) = lib.nodes.get(&id) {
                        self.renaming = Some((id, n.title.clone()));
                        self.rename_focus_pending = true;
                    }
                }
            }
            Act::Trash(id) => {
                self.flush();
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.trash(id);
                    if self.selected == Some(id) {
                        self.selected = None;
                        self.draft.clear();
                        self.draft_of = None;
                    }
                    self.set_status("已移入回收站");
                }
            }
            Act::Star(id) => {
                if let Some(lib) = self.lib.as_mut() {
                    if let Some(node) = lib.nodes.get_mut(&id) {
                        node.starred = !node.starred;
                        let snap = node.clone();
                        let _ = lib.save_node(snap);
                    }
                }
            }
            Act::Up(id) => {
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.reorder(id, -1);
                }
            }
            Act::Down(id) => {
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.reorder(id, 1);
                }
            }
            Act::Indent(id) => {
                let target = self.lib.as_ref().and_then(|lib| {
                    let node = lib.nodes.get(&id)?;
                    let siblings = lib.children(node.parent);
                    let pos = siblings.iter().position(|x| *x == id)?;
                    if pos == 0 {
                        return None;
                    }
                    Some(siblings[pos - 1])
                });
                if let Some(parent) = target {
                    if let Some(lib) = self.lib.as_mut() {
                        let _ = lib.move_node(id, Some(parent));
                    }
                    self.expanded.insert(parent);
                }
            }
            Act::Outdent(id) => {
                let grand = self.lib.as_ref().and_then(|lib| {
                    let node = lib.nodes.get(&id)?;
                    let p = node.parent?;
                    lib.nodes.get(&p).and_then(|n| n.parent)
                });
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.move_node(id, grand);
                }
            }
            Act::Restore(id) => {
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.restore(id);
                    self.set_status("已从回收站恢复");
                }
            }
            Act::Purge(id) => {
                self.dialog = Some(Dialog::Purge(id));
            }
            Act::Attach(id) => {
                let is_note = self
                    .lib
                    .as_ref()
                    .and_then(|l| l.nodes.get(&id))
                    .map(|n| n.is_note())
                    .unwrap_or(false);
                if is_note {
                    self.picker = Some(
                        Picker::new(PickMode::OpenFile, Purpose::AttachFiles, None)
                            .with_dir(home_dir()),
                    );
                    self.picker_purpose = Some(Purpose::AttachFiles);
                }
            }
            Act::Open(id) => self.select(id),
        }
    }

    // ---------------- 顶部菜单 ----------------

    fn top_bar(&mut self, ctx: &egui::Context) {
        let encrypted = self.lib.as_ref().map(|l| l.is_encrypted()).unwrap_or(false);
        let has_lib = self.lib.is_some();
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("文件", |ui| {
                    if ui.button("新建知识库…").clicked() {
                        self.picker = Some(
                            Picker::new(PickMode::SaveFile, Purpose::NewLibrary, Some("inkbase"))
                                .with_name("我的知识库.inkbase"),
                        );
                        self.picker_purpose = Some(Purpose::NewLibrary);
                        ui.close_menu();
                    }
                    if ui.button("打开知识库…").clicked() {
                        self.picker = Some(Picker::new(
                            PickMode::OpenFile,
                            Purpose::OpenLibrary,
                            Some("inkbase"),
                        ));
                        self.picker_purpose = Some(Purpose::OpenLibrary);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("立即保存  Ctrl+S").clicked() {
                        self.flush();
                        self.set_status("已保存");
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("导入 Markdown…").clicked() {
                        let parent = self
                            .selected
                            .and_then(|id| self.lib.as_ref().and_then(|l| l.nodes.get(&id)))
                            .map(|n| if n.is_note() { n.parent } else { Some(n.id) })
                            .unwrap_or(None);
                        self.picker = Some(
                            Picker::new(PickMode::OpenFile, Purpose::ImportFiles, Some("md"))
                                .with_dir(home_dir()),
                        );
                        self.picker_purpose = Some(Purpose::ImportFiles);
                        self.pending_import_parent = parent;
                        ui.close_menu();
                    }
                    if ui.button("导入 Word (.docx)…").clicked() {
                        let parent = self
                            .selected
                            .and_then(|id| self.lib.as_ref().and_then(|l| l.nodes.get(&id)))
                            .map(|n| if n.is_note() { n.parent } else { Some(n.id) })
                            .unwrap_or(None);
                        self.picker = Some(
                            Picker::new(PickMode::OpenFile, Purpose::ImportWord, Some("docx"))
                                .with_dir(home_dir()),
                        );
                        self.picker_purpose = Some(Purpose::ImportWord);
                        self.pending_import_parent = parent;
                        ui.close_menu();
                    }
                    if ui.button("导入 MyBase 导出数据…").clicked() {
                        let parent = self
                            .selected
                            .and_then(|id| self.lib.as_ref().and_then(|l| l.nodes.get(&id)))
                            .map(|n| if n.is_note() { n.parent } else { Some(n.id) })
                            .unwrap_or(None);
                        self.picker = Some(
                            Picker::new(PickMode::OpenAny, Purpose::ImportMyBase, None)
                                .with_dir(home_dir()),
                        );
                        self.picker_purpose = Some(Purpose::ImportMyBase);
                        self.pending_import_parent = parent;
                        ui.close_menu();
                    }
                    if ui.button("整库导出为 Markdown…").clicked() {
                        self.picker = Some(Picker::new(
                            PickMode::OpenFolder,
                            Purpose::ExportDir,
                            None,
                        ));
                        self.picker_purpose = Some(Purpose::ExportDir);
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.add_enabled_ui(has_lib, |ui| {
                        if ui.button("库维护 / 压缩整理…").clicked() {
                            self.dialog = Some(Dialog::Maintain {
                                clear_trash: false,
                                drop_orphans: false,
                                report: None,
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if encrypted {
                            if ui.button("修改密码…").clicked() {
                                self.dialog = Some(Dialog::Password {
                                    mode: PwMode::Change,
                                    old: String::new(),
                                    p1: String::new(),
                                    p2: String::new(),
                                    err: None,
                                });
                                ui.close_menu();
                            }
                            if ui.button("取消加密…").clicked() {
                                self.dialog = Some(Dialog::Password {
                                    mode: PwMode::Remove,
                                    old: String::new(),
                                    p1: String::new(),
                                    p2: String::new(),
                                    err: None,
                                });
                                ui.close_menu();
                            }
                        } else if ui.button("设置密码…").clicked() {
                            self.dialog = Some(Dialog::Password {
                                mode: PwMode::Set,
                                old: String::new(),
                                p1: String::new(),
                                p2: String::new(),
                                err: None,
                            });
                            ui.close_menu();
                        }
                    });
                    ui.separator();
                    if ui.button("退出").clicked() {
                        self.flush();
                        self.config.save();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button("笔记", |ui| {
                    let parent = self.root_for_new();
                    if ui.button("新建笔记  Ctrl+N").clicked() {
                        self.apply(Act::NewNote(parent), ctx);
                        ui.close_menu();
                    }
                    if ui.button("新建文件夹").clicked() {
                        self.apply(Act::NewFolder(parent), ctx);
                        ui.close_menu();
                    }
                    ui.separator();
                    if let Some(id) = self.selected {
                        if ui.button("重命名  F2").clicked() {
                            self.apply(Act::Rename(id), ctx);
                            ui.close_menu();
                        }
                        if ui.button("移入回收站").clicked() {
                            self.apply(Act::Trash(id), ctx);
                            ui.close_menu();
                        }
                    }
                });

                ui.menu_button("视图", |ui| {
                    let mut view = self.view;
                    ui.radio_value(&mut view, ViewMode::Edit, "只显示编辑");
                    ui.radio_value(&mut view, ViewMode::Split, "左右分栏");
                    ui.radio_value(&mut view, ViewMode::Preview, "只显示预览");
                    self.view = view;
                    ui.separator();
                    let mut dark = self.config.dark;
                    if ui.checkbox(&mut dark, "深色模式").changed() {
                        self.config.dark = dark;
                        apply_theme(ctx, dark);
                        self.config.save();
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("A-").clicked() {
                            self.config.zoom = (self.config.zoom - 0.1).clamp(0.7, 2.0);
                            ctx.set_zoom_factor(self.config.zoom);
                            self.config.save();
                        }
                        if ui.button("A+").clicked() {
                            self.config.zoom = (self.config.zoom + 0.1).clamp(0.7, 2.0);
                            ctx.set_zoom_factor(self.config.zoom);
                            self.config.save();
                        }
                        ui.label(format!("{:.0}%", self.config.zoom * 100.0));
                    });
                });

                ui.menu_button("帮助", |ui| {
                    if ui.button("快捷键").clicked() {
                        self.dialog = Some(Dialog::Shortcuts);
                        ui.close_menu();
                    }
                    if ui.button("关于 InkBase").clicked() {
                        self.dialog = Some(Dialog::About);
                        ui.close_menu();
                    }
                });


            });

            // 第二行：常用操作 + 搜索
            ui.horizontal(|ui| {
                if ui.button("＋ 笔记").clicked() {
                    let parent = self.root_for_new();
                    self.apply(Act::NewNote(parent), ctx);
                }
                if ui.button("＋ 文件夹").clicked() {
                    let parent = self.root_for_new();
                    self.apply(Act::NewFolder(parent), ctx);
                }
                ui.separator();
                if ui.button("💾 保存").clicked() {
                    self.flush();
                    self.set_status("已保存");
                }
                ui.separator();
                ui.label("🔍");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .desired_width(240.0)
                        .hint_text("搜索标题和正文  Ctrl+F"),
                );
                if resp.changed() {
                    self.refresh_search();
                }
                if !self.query.is_empty() && ui.button("✕").clicked() {
                    self.query.clear();
                    self.refresh_search();
                }
                ui.separator();
                ui.selectable_value(&mut self.view, ViewMode::Edit, "编辑");
                ui.selectable_value(&mut self.view, ViewMode::Split, "分栏");
                ui.selectable_value(&mut self.view, ViewMode::Preview, "预览");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dark = self.config.dark;
                    if ui
                        .selectable_label(dark, if dark { "深色" } else { "浅色" })
                        .on_hover_text("切换深浅色")
                        .clicked()
                    {
                        self.config.dark = !dark;
                        apply_theme(ctx, self.config.dark);
                        self.config.save();
                    }
                });
            });
        });
    }

    /// 首次使用时生成一个演示库，方便立刻看到效果
    fn create_demo_library(&mut self) {
        let path = home_dir().join("InkBase演示.inkbase");
        self.open_library(path);
        if self.lib.is_none() {
            return;
        }
        let mut first_note: Option<u64> = None;
        let empty = self.lib.as_ref().map(|l| l.count_notes() == 0).unwrap_or(false);
        if empty {
            if let Some(lib) = self.lib.as_mut() {
                if let Ok(folder) = lib.create_node(None, Kind::Folder, "使用指南") {
                    if let Ok(n1) = lib.create_node(Some(folder), Kind::Note, "快速上手") {
                        let _ = lib.save_body(n1, DEMO_QUICK);
                        first_note = Some(n1);
                    }
                    if let Ok(n2) = lib.create_node(Some(folder), Kind::Note, "Markdown 语法速查") {
                        let _ = lib.save_body(n2, DEMO_MD);
                    }
                }
                if let Ok(n3) = lib.create_node(None, Kind::Note, "我的第一条笔记") {
                    let _ = lib.save_body(n3, DEMO_FIRST);
                }
            }
        }
        let roots = self
            .lib
            .as_ref()
            .map(|l| l.children(None))
            .unwrap_or_default();
        for id in roots {
            self.expanded.insert(id);
        }
        if let Some(id) = first_note {
            self.selected = None;
            self.select(id);
        }
        self.set_status("示例知识库已创建，可以直接改着用");
    }

    fn root_for_new(&self) -> Option<u64> {
        match self.selected.and_then(|id| self.lib.as_ref().and_then(|l| l.nodes.get(&id))) {
            Some(node) if node.is_note() => node.parent,
            Some(node) => Some(node.id),
            None => None,
        }
    }

    fn refresh_search(&mut self) {
        self.last_query = self.query.clone();
        self.hits = match &self.lib {
            Some(lib) => lib.search_tagged(&self.query, self.tag_filter.as_deref()),
            None => Vec::new(),
        };
    }

    // ---------------- 左侧目录树 ----------------

    fn tree_panel(&mut self, ctx: &egui::Context) {
        let mut acts: Vec<Act> = Vec::new();
        let mut rename_commit: Option<(u64, String, bool)> = None;

        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(290.0)
            .width_range(200.0..=520.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("📚").size(16.0));
                    let title = self
                        .lib
                        .as_ref()
                        .map(|l| l.title.clone())
                        .unwrap_or_else(|| "未打开知识库".into());
                    ui.label(RichText::new(title).strong().size(15.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.selectable_value(&mut self.tree_mode, TreeMode::Timeline, "时间线");
                        ui.selectable_value(&mut self.tree_mode, TreeMode::Outline, "大纲");
                    });
                });
                ui.add_space(4.0);

                // 标签筛选条
                if self.lib.is_some() {
                    let tags: Vec<(String, usize)> = self
                        .lib
                        .as_ref()
                        .map(|l| l.all_tags())
                        .unwrap_or_default();
                    if !tags.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("🏷").small());
                            let all = if self.tag_filter.is_none() {
                                RichText::new("全部").small().strong()
                            } else {
                                RichText::new("全部").small().weak()
                            };
                            if ui.button(all).clicked() {
                                self.tag_filter = None;
                                self.refresh_search();
                            }
                            for (name, count) in tags.iter().take(24) {
                                let active = self.tag_filter.as_deref() == Some(name.as_str());
                                let text = if active {
                                    RichText::new(format!("{} {}", name, count)).small().strong()
                                } else {
                                    RichText::new(format!("{} {}", name, count)).small().weak()
                                };
                                if ui.button(text).clicked() {
                                    self.tag_filter = if active {
                                        None
                                    } else {
                                        Some(name.clone())
                                    };
                                    self.refresh_search();
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }
                }

                if self.lib.is_none() {
                    ui.add_space(20.0);
                    ui.label(RichText::new("还没有打开知识库").weak());
                    ui.add_space(8.0);
                    if ui.button("新建知识库").clicked() {
                        self.picker = Some(
                            Picker::new(PickMode::SaveFile, Purpose::NewLibrary, Some("inkbase"))
                                .with_name("我的知识库.inkbase"),
                        );
                        self.picker_purpose = Some(Purpose::NewLibrary);
                    }
                    if ui.button("打开已有知识库").clicked() {
                        self.picker = Some(Picker::new(
                            PickMode::OpenFile,
                            Purpose::OpenLibrary,
                            Some("inkbase"),
                        ));
                        self.picker_purpose = Some(Purpose::OpenLibrary);
                    }
                    if ui.button("创建示例知识库").clicked() {
                        self.create_demo_library();
                    }
                    return;
                }

                // 搜索结果优先显示（有关键词或按标签筛选时）
                let showing_filter = !self.query.trim().is_empty() || self.tag_filter.is_some();
                if showing_filter {
                    let label = match (&self.tag_filter, self.query.trim().is_empty()) {
                        (Some(t), true) => format!("标签「{}」· {} 条结果", t, self.hits.len()),
                        (Some(t), false) => format!(
                            "搜索「{}」+ 标签「{}」· {} 条结果",
                            self.query, t, self.hits.len()
                        ),
                        _ => format!("搜索「{}」· {} 条结果", self.query, self.hits.len()),
                    };
                    ui.label(RichText::new(label).small().weak());
                    ui.separator();
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        let hits = self.hits.clone();
                        for (id, title, snippet) in hits {
                            let resp = ui.add(
                                egui::Label::new(
                                    RichText::new(format!("📄 {}", title)).size(13.5),
                                )
                                .sense(egui::Sense::click())
                                .wrap(),
                            );
                            if resp.clicked() {
                                acts.push(Act::Select(id));
                            }
                            if !snippet.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(snippet).small().weak().italics(),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(4.0);
                            ui.separator();
                        }
                        if self.hits.is_empty() {
                            ui.add_space(10.0);
                            ui.label(RichText::new("没有匹配的内容").weak());
                        }
                    });
                    return;
                }

                if self.tree_mode == TreeMode::Timeline {
                    self.timeline_view(ui, &mut acts);
                }

                let rows = if self.tree_mode == TreeMode::Outline {
                    self.build_rows()
                } else {
                    Vec::new()
                };
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.style_mut().spacing.item_spacing.y = 1.0;
                        let row_h = 23.0;
                        let width = ui.available_width();
                        for row in &rows {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(width, row_h),
                                egui::Sense::click(),
                            );
                            let selected = self.selected == Some(row.id);
                            if selected {
                                ui.painter().rect_filled(
                                    rect,
                                    4.0,
                                    ui.visuals().selection.bg_fill.gamma_multiply(0.85),
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    4.0,
                                    ui.visuals().widgets.hovered.bg_fill.gamma_multiply(0.5),
                                );
                            }

                            let clip = ui.painter().with_clip_rect(rect);
                            let mut x = rect.left() + 6.0 + row.depth as f32 * 15.0;
                            let mid = rect.center().y;

                            // 展开箭头（直接绘制三角形，避免字体缺字）
                            if row.has_children || row.kind == Kind::Folder {
                                let open = self.expanded.contains(&row.id);
                                let c = ui.visuals().weak_text_color();
                                let cx = x + 4.0;
                                let pts = if open {
                                    vec![
                                        egui::pos2(cx - 4.0, mid - 2.0),
                                        egui::pos2(cx + 4.0, mid - 2.0),
                                        egui::pos2(cx, mid + 3.0),
                                    ]
                                } else {
                                    vec![
                                        egui::pos2(cx - 2.0, mid - 4.0),
                                        egui::pos2(cx - 2.0, mid + 4.0),
                                        egui::pos2(cx + 3.0, mid),
                                    ]
                                };
                                ui.painter().add(egui::Shape::convex_polygon(
                                    pts,
                                    c,
                                    egui::Stroke::NONE,
                                ));
                            }
                            x += 14.0;

                            // 图标
                            let icon = match row.kind {
                                Kind::Folder => {
                                    if self.expanded.contains(&row.id) {
                                        "📂"
                                    } else {
                                        "📁"
                                    }
                                }
                                Kind::Note => {
                                    if row.attachments > 0 {
                                        "📎"
                                    } else {
                                        "📄"
                                    }
                                }
                            };
                            clip.text(
                                egui::pos2(x, mid),
                                Align2::LEFT_CENTER,
                                icon,
                                FontId::new(12.5, FontFamily::Proportional),
                                ui.visuals().text_color(),
                            );
                            x += 18.0;

                            // 标题 / 重命名输入框
                            let renaming_this =
                                self.renaming.as_ref().map(|(rid, _)| *rid) == Some(row.id);
                            if renaming_this {
                                let edit_rect = egui::Rect::from_min_max(
                                    egui::pos2(x, rect.top() + 1.0),
                                    egui::pos2(rect.right() - 4.0, rect.bottom() - 1.0),
                                );
                                if let Some((_, buf)) = self.renaming.as_mut() {
                                    let te = egui::TextEdit::singleline(buf)
                                        .id(egui::Id::new(("rename", row.id)))
                                        .desired_width(edit_rect.width())
                                        .font(egui::TextStyle::Body);
                                    let out = ui.put(edit_rect, te);

                                    if self.rename_focus_pending {
                                        // 只在进入重命名的第一帧抢焦点。
                                        // 每帧都 request_focus 会让 lost_focus 永远不触发。
                                        out.request_focus();
                                        self.rename_focus_pending = false;
                                    } else {
                                        let focused = out.has_focus();
                                        let enter = focused
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        let esc = focused
                                            && ui.input(|i| i.key_pressed(egui::Key::Escape));
                                        if enter {
                                            rename_commit = Some((row.id, buf.clone(), true));
                                        } else if esc {
                                            rename_commit =
                                                Some((row.id, String::new(), false));
                                        } else if out.lost_focus() {
                                            // 点击别处 = 提交
                                            rename_commit = Some((row.id, buf.clone(), true));
                                        }
                                    }
                                }
                            } else {
                                let color = if selected {
                                    ui.visuals().strong_text_color()
                                } else {
                                    ui.visuals().text_color()
                                };
                                let mut label = row.title.clone();
                                if row.starred {
                                    label.push_str(" ★");
                                }
                                clip.text(
                                    egui::pos2(x, mid),
                                    Align2::LEFT_CENTER,
                                    label,
                                    FontId::new(13.5, self.strong.clone()),
                                    color,
                                );
                            }

                            // 交互
                            if resp.clicked() && !renaming_this {
                                acts.push(Act::Select(row.id));
                            }
                            if resp.double_clicked() {
                                if row.kind == Kind::Folder || row.has_children {
                                    acts.push(Act::Toggle(row.id));
                                }
                            }
                            resp.context_menu(|ui| {
                                if ui.button("新建子笔记").clicked() {
                                    acts.push(Act::NewNote(Some(row.id)));
                                    ui.close_menu();
                                }
                                if ui.button("新建子文件夹").clicked() {
                                    acts.push(Act::NewFolder(Some(row.id)));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("重命名").clicked() {
                                    acts.push(Act::Rename(row.id));
                                    ui.close_menu();
                                }
                                if ui.button("标星 / 取消").clicked() {
                                    acts.push(Act::Star(row.id));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("上移").clicked() {
                                    acts.push(Act::Up(row.id));
                                    ui.close_menu();
                                }
                                if ui.button("下移").clicked() {
                                    acts.push(Act::Down(row.id));
                                    ui.close_menu();
                                }
                                if ui.button("降为子级").clicked() {
                                    acts.push(Act::Indent(row.id));
                                    ui.close_menu();
                                }
                                if ui.button("提升一级").clicked() {
                                    acts.push(Act::Outdent(row.id));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if row.kind == Kind::Note && ui.button("添加附件…").clicked() {
                                    acts.push(Act::Attach(row.id));
                                    ui.close_menu();
                                }
                                if ui.button("移入回收站").clicked() {
                                    acts.push(Act::Trash(row.id));
                                    ui.close_menu();
                                }
                            });
                        }

                        // 回收站放进同一个滚动区：原来放在滚动区外只留 46px，
                        // 展开的内容被窗口底部裁掉，看起来就是“点不开”。
                        ui.add_space(10.0);
                        let deleted =
                            self.lib.as_ref().map(|l| l.deleted_nodes()).unwrap_or_default();
                        ui.separator();
                        let header = format!("🗑 回收站 ({})", deleted.len());
                        // CollapsingHeader 默认拿标题文字当 id，(0)→(1) 一变
                        // egui 会当成新控件，展开状态被 default_open(false) 重置。
                        // egui 0.29 用 id_salt 为动态标题指定稳定 id。
                        egui::CollapsingHeader::new(RichText::new(header).size(13.0))
                            .id_salt("inkbase-trash-header")
                            .default_open(false)
                            .show(ui, |ui| {
                                if deleted.is_empty() {
                                    ui.label(RichText::new("空").weak().small());
                                } else {
                                    for id in deleted.iter().take(200) {
                                        let (title, kind) = self
                                            .lib
                                            .as_ref()
                                            .and_then(|l| l.nodes.get(id))
                                            .map(|n| (n.title.clone(), n.kind))
                                            .unwrap_or((String::new(), Kind::Note));
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(if kind == Kind::Folder {
                                                    format!("📁 {}", title)
                                                } else {
                                                    format!("📄 {}", title)
                                                })
                                                .small(),
                                            );
                                            if ui.small_button("恢复").clicked() {
                                                acts.push(Act::Restore(*id));
                                            }
                                            if ui.small_button("彻底删除").clicked() {
                                                acts.push(Act::Purge(*id));
                                            }
                                        });
                                    }
                                }
                            });
                    });
            });

        if let Some((id, name, commit)) = rename_commit {
            if commit && !name.trim().is_empty() {
                if let Some(lib) = self.lib.as_mut() {
                    if let Some(node) = lib.nodes.get_mut(&id) {
                        node.title = name.trim().to_string();
                        node.updated = crate::store::now();
                        let snap = node.clone();
                        let _ = lib.save_node(snap);
                    }
                }
                if self.selected == Some(id) {
                    self.title_buf = name.trim().to_string();
                }
            }
            self.renaming = None;
            self.rename_focus_pending = false;
        }

        for act in acts {
            self.apply(act, ctx);
        }
    }

    // ---------------- 中间编辑区 ----------------

    fn editor_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.lib.is_none() {
                ui.vertical_centered(|ui| {
                    ui.add_space(80.0);
                    ui.label(RichText::new("InkBase").size(34.0).strong());
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("本地优先的树形知识库 · 单文件存储 · 全文搜索 · 附件管理")
                            .size(14.0)
                            .weak(),
                    );
                    ui.add_space(20.0);
                    if ui.button("新建知识库…").clicked() {
                        self.picker = Some(
                            Picker::new(PickMode::SaveFile, Purpose::NewLibrary, Some("inkbase"))
                                .with_name("我的知识库.inkbase"),
                        );
                        self.picker_purpose = Some(Purpose::NewLibrary);
                    }
                    if ui.button("打开知识库…").clicked() {
                        self.picker = Some(Picker::new(
                            PickMode::OpenFile,
                            Purpose::OpenLibrary,
                            Some("inkbase"),
                        ));
                        self.picker_purpose = Some(Purpose::OpenLibrary);
                    }
                    ui.add_space(4.0);
                    if ui.button("创建示例知识库（推荐先看这个）").clicked() {
                        self.create_demo_library();
                    }
                    if let Some(err) = &self.lib_error {
                        ui.add_space(10.0);
                        ui.colored_label(Color32::from_rgb(200, 80, 60), err.as_str());
                    }
                });
                return;
            }

            let node = match self.current_node() {
                Some(n) => n.clone(),
                None => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(100.0);
                        ui.label(RichText::new("从左侧选择一条笔记，或按 Ctrl+N 新建").weak());
                    });
                    return;
                }
            };

            if node.kind == Kind::Folder {
                self.folder_view(ui, &node);
                return;
            }

            // 标题
            ui.add_space(6.0);
            let mut title = self.title_buf.clone();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut title)
                    .font(FontId::new(24.0, self.strong.clone()))
                    .desired_width(f32::INFINITY)
                    .frame(false)
                    .hint_text("无标题"),
            );
            if resp.changed() {
                self.title_buf = title.clone();
                if let Some(lib) = self.lib.as_mut() {
                    if let Some(n) = lib.nodes.get_mut(&node.id) {
                        n.title = title.clone();
                        n.updated = crate::store::now();
                        let snap = n.clone();
                        let _ = lib.save_node(snap);
                    }
                }
            }

            // 元信息
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "创建 {} · 更新 {} · {} 字",
                        fmt_time(node.created),
                        fmt_time(node.updated),
                        self.draft.chars().count()
                    ))
                    .small()
                    .weak(),
                );
                if node.starred {
                    ui.label(RichText::new("★").color(Color32::from_rgb(220, 160, 40)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("📎 附件").clicked() {
                        self.apply(Act::Attach(node.id), ctx);
                    }
                });
            });
            ui.add_space(4.0);

            // 标签编辑
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("🏷").small().weak());
                let mut removed: Option<String> = None;
                for tag in &node.tags {
                    let text = format!("{} ✕", tag);
                    if ui.small_button(&text).clicked() {
                        removed = Some(tag.clone());
                    }
                }
                if let Some(tag) = removed {
                    let mut tags = node.tags.clone();
                    tags.retain(|t| t != &tag);
                    if let Some(lib) = self.lib.as_mut() {
                        let _ = lib.set_tags(node.id, tags);
                    }
                }
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.tag_input)
                        .desired_width(120.0)
                        .hint_text("加标签")
                        .font(egui::TextStyle::Small),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let tag = self.tag_input.trim().to_string();
                    if !tag.is_empty() {
                        let mut tags = node.tags.clone();
                        tags.push(tag);
                        if let Some(lib) = self.lib.as_mut() {
                            let _ = lib.set_tags(node.id, tags);
                        }
                        self.tag_input.clear();
                    }
                }
            });
            ui.add_space(4.0);

            self.attachments_ui(ui, &node);
            ui.separator();

            // 编辑 / 预览
            let available = ui.available_size();
            match self.view {
                ViewMode::Edit => {
                    self.editor_ui(ui, available.y);
                }
                ViewMode::Preview => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.draft.trim().is_empty() {
                                ui.add_space(20.0);
                                ui.label(RichText::new("（这条笔记还是空的）").weak());
                            } else {
                                self.render_preview(ui);
                            }
                        });
                }
                ViewMode::Split => {
                    let half = (available.x - 24.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(half, available.y),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.label(RichText::new("编辑（Markdown）").small().weak());
                                self.editor_ui(ui, available.y - 18.0);
                            },
                        );
                        ui.separator();
                        ui.allocate_ui_with_layout(
                            egui::vec2(half, available.y),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.label(RichText::new("预览").small().weak());
                                egui::ScrollArea::vertical()
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        self.render_preview(ui);
                                    });
                            },
                        );
                    });
                }
            }
        });
    }

    /// 时间线：按更新时间倒序列出所有笔记，点击直达
    fn timeline_view(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let mut notes: Vec<(u64, String, i64, Vec<String>)> = self
            .lib
            .as_ref()
            .map(|l| {
                l.nodes
                    .values()
                    .filter(|n| n.is_note() && !n.deleted)
                    .map(|n| (n.id, n.title.clone(), n.updated, n.tags.clone()))
                    .collect()
            })
            .unwrap_or_default();
        notes.sort_by(|a, b| b.2.cmp(&a.2));

        if notes.is_empty() {
            ui.label(RichText::new("（还没有笔记）").weak().small());
            return;
        }
        ui.label(RichText::new(format!("共 {} 条笔记", notes.len())).small().weak());
        ui.add_space(4.0);
        for (id, title, updated, tags) in notes.into_iter().take(300) {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Label::new(RichText::new(title).size(13.0))
                            .sense(egui::Sense::click()),
                    )
                    .clicked()
                {
                    acts.push(Act::Select(id));
                }
                ui.label(RichText::new(fmt_time(updated)).small().weak());
                for tag in tags.iter().take(3) {
                    ui.label(RichText::new(format!("#{}", tag)).small().weak());
                }
            });
            ui.separator();
        }
    }

    /// 渲染 Markdown 预览，`![](blob:N)` 显示成真实图片
    fn render_preview(&self, ui: &mut egui::Ui) {
        let strong = self.strong.clone();
        // 先把要用到的图片取出来，避免闭包里再借用 self
        let blobs: std::collections::HashMap<String, std::sync::Arc<[u8]>> = {
            let mut map = std::collections::HashMap::new();
            if let Some(lib) = &self.lib {
                // 扫正文里所有 ![](blob:N)
                let mut rest = self.draft.as_str();
                while let Some(pos) = rest.find("blob:") {
                    let tail = &rest[pos..];
                    let digits: String = tail[5..]
                        .chars()
                        .take_while(|c| c.is_ascii_digit())
                        .collect();
                    if !digits.is_empty() {
                        if let Ok(id) = digits.parse::<u64>() {
                            if let Some(bytes) = lib.blob_bytes(id) {
                                map.insert(format!("blob:{}", id), bytes.into());
                            }
                        }
                    }
                    rest = &tail[5..];
                }
            }
            map
        };
        md::render_with_images(ui, &self.draft, &strong, 15.0, &|src| {
            blobs.get(src).cloned()
        });
    }

    fn folder_view(&mut self, ui: &mut egui::Ui, node: &Node) {
        ui.add_space(10.0);
        ui.label(RichText::new(format!("📂 {}", node.title)).size(24.0).strong());
        ui.add_space(4.0);
        let count = self
            .lib
            .as_ref()
            .map(|l| l.children(Some(node.id)).len())
            .unwrap_or(0);
        ui.label(RichText::new(format!("{} 个子项", count)).small().weak());
        ui.add_space(14.0);
        if ui.button("＋ 在此新建笔记").clicked() {
            self.apply(Act::NewNote(Some(node.id)), ui.ctx());
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        let child_ids = self
            .lib
            .as_ref()
            .map(|l| l.children(Some(node.id)))
            .unwrap_or_default();
        let mut clicked: Option<u64> = None;
        for id in child_ids {
            let info = self
                .lib
                .as_ref()
                .and_then(|l| l.nodes.get(&id))
                .map(|c| (c.title.clone(), c.is_note()));
            if let Some((title, is_note)) = info {
                let icon = if is_note { "📄" } else { "📂" };
                if ui
                    .add(
                        egui::Label::new(RichText::new(format!("{} {}", icon, title)).size(14.0))
                            .sense(egui::Sense::click()),
                    )
                    .clicked()
                {
                    clicked = Some(id);
                }
            }
        }
        if let Some(id) = clicked {
            self.apply(Act::Open(id), ui.ctx());
        }
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, height: f32) {
        // 格式工具栏
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("格式").small().weak());
            if ui.small_button("B").on_hover_text("粗体 Ctrl+B").clicked() {
                self.wrap_selection("**", "**", "粗体文字");
            }
            if ui.small_button("I").on_hover_text("斜体 Ctrl+I").clicked() {
                self.wrap_selection("*", "*", "斜体文字");
            }
            if ui.small_button("H").on_hover_text("标题").clicked() {
                self.insert_at_cursor("\n## 标题\n");
            }
            if ui.small_button("列表").clicked() {
                self.insert_at_cursor("\n- 项目一\n- 项目二\n");
            }
            if ui.small_button("表格").on_hover_text("插入 3×3 表格骨架").clicked() {
                self.insert_at_cursor(
                    "\n| 列1 | 列2 | 列3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n| 内容 | 内容 | 内容 |\n",
                );
            }
            if ui.small_button("引用").clicked() {
                self.insert_at_cursor("\n> 引用内容\n");
            }
            if ui.small_button("代码").clicked() {
                self.insert_at_cursor("\n```\n代码\n```\n");
            }
        });

        let mut text = self.draft.clone();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(height.max(80.0))
            .show(ui, |ui| {
                let out = egui::TextEdit::multiline(&mut text)
                    .id(self.editor_id)
                    .font(FontId::new(14.5, FontFamily::Monospace))
                    .desired_width(f32::INFINITY)
                    .desired_rows(24)
                    .hint_text("开始记录…支持 Markdown：# 标题、**粗体**、- 列表、> 引用、``` 代码块")
                    .show(ui);
                if let Some(range) = out.state.cursor.char_range() {
                    let a = range.primary.index.min(range.secondary.index);
                    let b = range.primary.index.max(range.secondary.index);
                    self.sel_range = Some((a, b));
                }
                if out.response.changed() {
                    self.draft = text.clone();
                    self.dirty = true;
                    self.last_change = ui.ctx().input(|i| i.time);
                }
            });
    }

    fn attachments_ui(&mut self, ui: &mut egui::Ui, node: &Node) {
        if node.attachments.is_empty() {
            return;
        }
        let mut remove: Option<u64> = None;
        let mut open: Option<u64> = None;
        let mut save: Option<u64> = None;
        let mut insert: Option<u64> = None;

        egui::CollapsingHeader::new(
            RichText::new(format!("📎 附件 ({})", node.attachments.len())).size(13.0),
        )
        .id_salt("attach")
        .default_open(true)
        .show(ui, |ui| {
            let metas: Vec<_> = node
                .attachments
                .iter()
                .filter_map(|id| self.lib.as_ref().and_then(|l| l.blob_meta(*id)))
                .collect();
            for meta in metas {
                ui.horizontal(|ui| {
                    ui.label(format!("📄 {}", meta.name));
                    ui.label(RichText::new(human_size(meta.size)).small().weak());
                    if ui.small_button("打开").clicked() {
                        open = Some(meta.id);
                    }
                    if ui.small_button("另存为").clicked() {
                        save = Some(meta.id);
                    }
                    if ui.small_button("插入正文").clicked() {
                        insert = Some(meta.id);
                    }
                    if ui.small_button("移除").clicked() {
                        remove = Some(meta.id);
                    }
                });
            }
        });

        if let Some(id) = open {
            self.open_blob(id);
        }
        if let Some(id) = save {
            let name = self
                .lib
                .as_ref()
                .and_then(|l| l.blob_meta(id))
                .map(|m| m.name)
                .unwrap_or_else(|| "attachment".into());
            self.picker = Some(
                Picker::new(PickMode::SaveFile, Purpose::SaveAttachment, None)
                    .with_dir(home_dir())
                    .with_name(&name),
            );
            self.picker_purpose = Some(Purpose::SaveAttachment);
            self.pending_blob = Some(id);
        }
        if let Some(id) = insert {
            if let Some(meta) = self.lib.as_ref().and_then(|l| l.blob_meta(id)) {
                let line = format!("\n[📎 {}](inkbase://blob/{})\n", meta.name, id);
                self.draft.push_str(&line);
                self.dirty = true;
                self.last_change = ui.ctx().input(|i| i.time);
            }
        }
        if let Some(id) = remove {
            self.remove_attachment(node.id, id);
        }
    }

    fn open_blob(&self, id: u64) {
        if let Some(bytes) = self.lib.as_ref().and_then(|l| l.blob_bytes(id)) {
            let name = self
                .lib
                .as_ref()
                .and_then(|l| l.blob_meta(id))
                .map(|m| m.name)
                .unwrap_or_else(|| format!("blob-{}", id));
            let dir = std::env::temp_dir().join("inkbase-preview");
            let _ = std::fs::create_dir_all(&dir);
            let target = dir.join(crate::store::sanitize(&name, "file"));
            if std::fs::write(&target, bytes).is_ok() {
                let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
            }
        }
    }

    fn remove_attachment(&mut self, node_id: u64, blob_id: u64) {
        if let Some(lib) = self.lib.as_mut() {
            if let Some(n) = lib.nodes.get_mut(&node_id) {
                n.attachments.retain(|x| *x != blob_id);
                let snap = n.clone();
                let _ = lib.save_node(snap);
            }
            let _ = lib.remove_blob(blob_id);
        }
    }

    /// 导入 Word(.docx)：转成 Markdown 正文，文档里的图片存为该笔记的附件
    fn import_docx(&mut self, path: &PathBuf, parent: Option<u64>) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.lib_error = Some(format!("读取文件失败：{}", e));
                return;
            }
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "未命名".into());
        let doc = match crate::docx::convert(&bytes, &stem) {
            Ok(d) => d,
            Err(e) => {
                self.lib_error = Some(e);
                return;
            }
        };

        let mut note_id: u64 = 0;
        let mut img_ok = 0usize;
        let mut failure: Option<String> = None;
        if let Some(lib) = self.lib.as_mut() {
            match lib.create_node(parent, Kind::Note, &doc.title) {
                Ok(id) => {
                    note_id = id;
                    let mut body = doc.markdown.clone();
                    for (name, data) in &doc.images {
                        if let Ok(blob) = lib.add_blob(name, data) {
                            if let Some(n) = lib.nodes.get_mut(&id) {
                                n.attachments.push(blob);
                                let snap = n.clone();
                                let _ = lib.save_node(snap);
                            }
                            // 把占位符换成可直接显示的图片链接
                            let placeholder = format!("〔图片 {} 已存为附件〕", name);
                            body = body.replace(&placeholder, &format!("![](blob:{})", blob));
                            img_ok += 1;
                        }
                    }
                    if let Err(e) = lib.save_body(id, &body) {
                        failure = Some(e);
                    }
                }
                Err(e) => failure = Some(e),
            }
        }
        if let Some(e) = failure {
            self.lib_error = Some(e);
            return;
        }
        if note_id == 0 {
            return;
        }

        if let Some(p) = parent {
            self.expanded.insert(p);
        }
        self.select(note_id);
        let mut msg = format!(
            "已导入 Word「{}」：{} 字，{} 张图片",
            doc.title,
            doc.markdown.chars().count(),
            img_ok
        );
        if !doc.notes.is_empty() {
            msg.push_str(&format!("（{} 条提示）", doc.notes.len()));
        }
        self.set_status(&msg);
    }

    /// 导入 MyBase 导出数据（OPML / HTML / HTML 目录树）
    fn import_mybase(&mut self, path: &PathBuf, parent: Option<u64>) {
        let (fmt, roots, notes) = match crate::mybase::parse(path.as_path()) {
            Ok(v) => v,
            Err(e) => {
                self.lib_error = Some(e);
                return;
            }
        };
        let mut failure: Option<String> = None;
        let mut counts = (0usize, 0usize, 0usize); // 文件夹, 笔记, 图片
        if let Some(lib) = self.lib.as_mut() {
            match lib.import_tree(&roots, parent) {
                Ok(c) => counts = c,
                Err(e) => failure = Some(e),
            }
        }
        if let Some(e) = failure {
            self.lib_error = Some(format!("导入失败：{}", e));
            return;
        }
        if let Some(p) = parent {
            self.expanded.insert(p);
        }
        let mut msg = format!(
            "已导入 {}：{} 个文件夹、{} 条笔记、{} 张图片",
            fmt.label(), counts.0, counts.1, counts.2
        );
        if !notes.is_empty() {
            msg.push_str(&format!("（{} 条提示）", notes.len()));
        }
        self.set_status(&msg);
    }

    fn add_attachment(&mut self, node_id: u64, path: &PathBuf) {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "附件".into());
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.lib_error = Some(format!("读取附件失败：{}", e));
                return;
            }
        };
        if let Some(lib) = self.lib.as_mut() {
            match lib.add_blob(&name, &bytes) {
                Ok(blob_id) => {
                    if let Some(n) = lib.nodes.get_mut(&node_id) {
                        n.attachments.push(blob_id);
                        let snap = n.clone();
                        let _ = lib.save_node(snap);
                    }
                    self.set_status(&format!("已添加附件 {}", name));
                }
                Err(e) => self.lib_error = Some(e),
            }
        }
    }

    // ---------------- 底部状态栏 ----------------

    fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(lib) = &self.lib {
                    ui.label(RichText::new(lib.path.to_string_lossy().to_string()).small().weak());
                    ui.separator();
                    ui.label(
                        RichText::new(format!("{} 条笔记", lib.count_notes()))
                            .small()
                            .weak(),
                    );
                    if lib.is_encrypted() {
                        ui.separator();
                        ui.label(
                            RichText::new("已加密")
                                .small()
                                .color(Color32::from_rgb(30, 120, 80)),
                        );
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.dirty {
                        ui.label(
                            RichText::new("未保存…")
                                .small()
                                .color(Color32::from_rgb(200, 150, 40)),
                        );
                    } else {
                        ui.label(RichText::new("已保存").small().weak());
                    }
                    if !self.status.is_empty() {
                        ui.separator();
                        ui.label(RichText::new(self.status.clone()).small().weak());
                    }
                });
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        match self.dialog {
            Some(Dialog::About) => {
                let mut open = true;
                egui::Window::new("关于 InkBase")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(RichText::new("InkBase 0.1").size(18.0).strong());
                        ui.add_space(4.0);
                        ui.label("纯 Rust 编写的本地树形知识库，思路参考 MyBase。");
                        ui.add_space(8.0);
                        ui.label("• 单文件存储（.inkbase），拷走即备份");
                        ui.label("• 目录树 + Markdown 编辑 + 实时预览");
                        ui.label("• 标题/正文全文搜索、附件内嵌、回收站");
                        ui.label("• 原生窗口，无浏览器内核，可运行于银河麒麟 ARM");
                        ui.add_space(8.0);
                        if let Some(w) = &self.font_warning {
                            ui.colored_label(Color32::from_rgb(200, 120, 40), w.as_str());
                        }
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Some(Dialog::Shortcuts) => {
                let mut open = true;
                egui::Window::new("快捷键")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).show(
                            ui,
                            |ui| {
                                for (k, v) in [
                                    ("Ctrl + N", "新建笔记"),
                                    ("Ctrl + Shift + N", "新建文件夹"),
                                    ("Ctrl + S", "立即保存"),
                                    ("Ctrl + F", "聚焦搜索框"),
                                    ("F2", "重命名当前项"),
                                    ("Ctrl + B", "加粗选中文字"),
                                    ("Ctrl + I", "斜体"),
                                    ("Ctrl + 1/2/3", "编辑 / 分栏 / 预览"),
                                ] {
                                    ui.label(RichText::new(k).monospace());
                                    ui.label(v);
                                    ui.end_row();
                                }
                            },
                        );
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Some(Dialog::Purge(id)) => {
                let mut open = true;
                let mut do_purge = false;
                let mut cancel = false;
                egui::Window::new("彻底删除")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        let title = self
                            .lib
                            .as_ref()
                            .and_then(|l| l.nodes.get(&id))
                            .map(|n| n.title.clone())
                            .unwrap_or_default();
                        ui.label(format!("确定要彻底删除「{}」及其全部子项吗？", title));
                        ui.label(RichText::new("此操作不可撤销。").small().weak());
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("彻底删除").clicked() {
                                do_purge = true;
                            }
                            if ui.button("取消").clicked() {
                                cancel = true;
                            }
                        });
                    });
                if do_purge {
                    if let Some(lib) = self.lib.as_mut() {
                        let _ = lib.purge(id);
                    }
                    self.set_status("已彻底删除");
                    self.dialog = None;
                } else if !open || cancel {
                    self.dialog = None;
                }
            }
            Some(Dialog::Unlock { .. }) => {
                let (path, mut pwd, err, size) = match &self.dialog {
                    Some(Dialog::Unlock {
                        path, pwd, err, size, ..
                    }) => (path.clone(), pwd.clone(), err.clone(), *size),
                    _ => (PathBuf::new(), String::new(), None, 0),
                };
                let mut open = true;
                let mut unlock = false;
                let mut cancel = false;
                egui::Window::new("解锁知识库")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new(path.to_string_lossy().to_string())
                                .small()
                                .weak(),
                        );
                        ui.add_space(6.0);
                        ui.label(format!(
                            "这个库已加密（{}），请输入密码：",
                            human_size(size)
                        ));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut pwd)
                                .password(true)
                                .hint_text("密码"),
                        );
                        if resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            unlock = true;
                        }
                        if let Some(e) = &err {
                            ui.colored_label(Color32::from_rgb(200, 70, 70), e.as_str());
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("解锁").clicked() {
                                unlock = true;
                            }
                            if ui.button("取消").clicked() {
                                cancel = true;
                            }
                        });
                    });
                if let Some(Dialog::Unlock { pwd: p, .. }) = self.dialog.as_mut() {
                    *p = pwd.clone();
                }
                if unlock {
                    self.dialog = None;
                    self.open_library_direct(path, Some(&pwd));
                } else if cancel || !open {
                    self.dialog = None;
                    self.set_status("已取消打开加密库");
                }
            }
            Some(Dialog::Maintain { .. }) => {
                let mut open = true;
                let mut do_tidy = false;
                let mut cancel = false;
                egui::Window::new("库维护")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        if let Some(Dialog::Maintain {
                            clear_trash,
                            drop_orphans,
                            report,
                        }) = self.dialog.as_mut()
                        {
                            if let Some(lib) = &self.lib {
                                let s = lib.stats();
                                egui::Grid::new("libstats")
                                    .num_columns(2)
                                    .spacing([18.0, 5.0])
                                    .show(ui, |ui| {
                                        for (k, v) in [
                                            ("笔记", format!("{} 条", s.notes)),
                                            ("文件夹", format!("{} 个", s.folders)),
                                            ("回收站", format!("{} 条", s.trash)),
                                            (
                                                "附件",
                                                format!(
                                                    "{} 个 / {}",
                                                    s.blobs,
                                                    human_size(s.blob_bytes)
                                                ),
                                            ),
                                            ("库文件", human_size(s.file_bytes)),
                                            (
                                                "加密",
                                                if s.encrypted {
                                                    "已开启"
                                                } else {
                                                    "未开启"
                                                }
                                                .to_string(),
                                            ),
                                        ] {
                                            ui.label(RichText::new(k).weak());
                                            ui.label(v);
                                            ui.end_row();
                                        }
                                    });
                            }
                            ui.separator();
                            ui.label("整理选项：");
                            ui.checkbox(clear_trash, "清空回收站（彻底删除）");
                            ui.checkbox(drop_orphans, "清理无主附件（不再被笔记引用）");
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "整理会真空压缩数据库，回收已删除内容占用的空间。",
                                )
                                .small()
                                .weak(),
                            );
                            if let Some(r) = report {
                                ui.add_space(6.0);
                                ui.colored_label(Color32::from_rgb(30, 120, 80), r.as_str());
                            }
                            ui.add_space(8.0);
                            if ui.button("立即整理").clicked() {
                                do_tidy = true;
                            }
                            if ui.button("关闭").clicked() {
                                cancel = true;
                            }
                        }
                    });
                if do_tidy {
                    let opts = match &self.dialog {
                        Some(Dialog::Maintain {
                            clear_trash,
                            drop_orphans,
                            ..
                        }) => (*clear_trash, *drop_orphans),
                        _ => (false, false),
                    };
                    self.flush();
                    if let Some(lib) = self.lib.as_mut() {
                        match lib.tidy(opts.0, opts.1) {
                            Ok(r) => {
                                let msg = format!(
                                    "整理完成：清空 {} 条、清理附件 {} 个（{}），文件 {} → {}，节省 {}",
                                    r.trash_removed,
                                    r.orphans_removed,
                                    human_size(r.orphans_bytes),
                                    human_size(r.before),
                                    human_size(r.after),
                                    human_size(r.saved())
                                );
                                if let Some(Dialog::Maintain { report, .. }) =
                                    self.dialog.as_mut()
                                {
                                    *report = Some(msg);
                                }
                                self.set_status("库整理完成");
                            }
                            Err(e) => {
                                if let Some(Dialog::Maintain { report, .. }) =
                                    self.dialog.as_mut()
                                {
                                    *report = Some(format!("整理失败：{}", e));
                                }
                            }
                        }
                    }
                }
                if !open || cancel {
                    self.dialog = None;
                }
            }
            Some(Dialog::Password { .. }) => {
                let (mode, mut old, mut p1, mut p2, err) = match &self.dialog {
                    Some(Dialog::Password {
                        mode, old, p1, p2, err,
                    }) => (*mode, old.clone(), p1.clone(), p2.clone(), err.clone()),
                    _ => (
                        PwMode::Set,
                        String::new(),
                        String::new(),
                        String::new(),
                        None,
                    ),
                };
                let title = match mode {
                    PwMode::Set => "设置密码",
                    PwMode::Change => "修改密码",
                    PwMode::Remove => "取消加密",
                };
                let mut open = true;
                let mut submit = false;
                let mut cancel = false;
                egui::Window::new(title)
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        match mode {
                            PwMode::Set => {
                                ui.label("开启后，标题、正文与附件都会以密文写入库文件。");
                                ui.label(
                                    RichText::new(crypto::algo_note()).small().weak(),
                                );
                                ui.add_space(6.0);
                                ui.label("新密码：");
                                ui.add(egui::TextEdit::singleline(&mut p1).password(true));
                                ui.label("再输一次：");
                                ui.add(egui::TextEdit::singleline(&mut p2).password(true));
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("首次加密需要重写整库，请耐心等待。")
                                        .small()
                                        .weak(),
                                );
                            }
                            PwMode::Change => {
                                ui.label("只需重新包裹数据密钥，正文和附件不会重写。");
                                ui.add_space(6.0);
                                ui.label("当前密码：");
                                ui.add(egui::TextEdit::singleline(&mut old).password(true));
                                ui.label("新密码：");
                                ui.add(egui::TextEdit::singleline(&mut p1).password(true));
                                ui.label("再输一次：");
                                ui.add(egui::TextEdit::singleline(&mut p2).password(true));
                            }
                            PwMode::Remove => {
                                ui.label(
                                    RichText::new("取消后，库内内容将以明文保存。")
                                        .color(Color32::from_rgb(190, 90, 30)),
                                );
                                ui.add_space(6.0);
                                ui.label("当前密码：");
                                ui.add(egui::TextEdit::singleline(&mut old).password(true));
                            }
                        }
                        if let Some(e) = &err {
                            ui.add_space(6.0);
                            ui.colored_label(Color32::from_rgb(200, 70, 70), e.as_str());
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("确定").clicked() {
                                submit = true;
                            }
                            if ui.button("取消").clicked() {
                                cancel = true;
                            }
                        });
                    });
                if let Some(Dialog::Password {
                    old: o, p1: a, p2: b, ..
                }) = self.dialog.as_mut()
                {
                    *o = old.clone();
                    *a = p1.clone();
                    *b = p2.clone();
                }
                if submit {
                    let result: std::result::Result<(), String> = match mode {
                        PwMode::Set | PwMode::Change => {
                            if p1 != p2 {
                                Err("两次输入的密码不一致".into())
                            } else if p1.is_empty() {
                                Err("密码不能为空".into())
                            } else {
                                self.flush();
                                match self.lib.as_mut() {
                                    Some(lib) if mode == PwMode::Set => {
                                        lib.set_password(Some(&p1))
                                    }
                                    Some(lib) => lib.change_password(&old, &p1),
                                    None => Err("没有打开的库".into()),
                                }
                            }
                        }
                        PwMode::Remove => {
                            self.flush();
                            match self.lib.as_ref() {
                                Some(lib) if lib.verify_password(&old) => {
                                    match self.lib.as_mut() {
                                        Some(lib) => lib.set_password(None),
                                        None => Err("没有打开的库".into()),
                                    }
                                }
                                Some(_) => Err("当前密码错误".into()),
                                None => Err("没有打开的库".into()),
                            }
                        }
                    };
                    match result {
                        Ok(()) => {
                            self.dialog = None;
                            self.set_status(match mode {
                                PwMode::Set => "密码已设置，库已加密",
                                PwMode::Change => "密码已修改",
                                PwMode::Remove => "已取消加密",
                            });
                        }
                        Err(e) => {
                            if let Some(Dialog::Password { err, .. }) = self.dialog.as_mut() {
                                *err = Some(e);
                            }
                        }
                    }
                } else if cancel || !open {
                    self.dialog = None;
                }
            }
            None => {}
        }
    }

    fn handle_picker(&mut self, ctx: &egui::Context) {
        let event = match self.picker.as_mut() {
            Some(p) => p.show(ctx),
            None => return,
        };
        let Some(event) = event else { return };
        let purpose = self.picker_purpose;
        self.picker = None;
        self.picker_purpose = None;

        let paths = match event {
            PickerEvent::Cancelled => return,
            PickerEvent::Chosen(p) => p,
        };
        let path = match paths.first().cloned() {
            Some(p) => p,
            None => return,
        };

        match purpose {
            Some(Purpose::NewLibrary) => {
                self.flush();
                self.open_library(path);
                if self.lib.is_some() {
                    self.set_status("已创建知识库");
                }
            }
            Some(Purpose::OpenLibrary) => {
                self.flush();
                self.open_library(path);
            }
            Some(Purpose::ImportFiles) => {
                let parent = self.pending_import_parent;
                if let Some(lib) = self.lib.as_mut() {
                    match lib.import_markdown(&path, parent) {
                        Ok(id) => {
                            self.set_status("已导入 Markdown");
                            self.select(id);
                        }
                        Err(e) => self.lib_error = Some(e),
                    }
                }
            }
            Some(Purpose::ImportWord) => {
                let parent = self.pending_import_parent;
                self.import_docx(&path, parent);
            }
            Some(Purpose::ImportMyBase) => {
                let parent = self.pending_import_parent;
                self.import_mybase(&path, parent);
            }
            Some(Purpose::ExportDir) => {
                if let Some(lib) = &self.lib {
                    match lib.export_markdown(&path) {
                        Ok(n) => self.set_status(&format!("已导出 {} 条笔记到 {}", n, path.display())),
                        Err(e) => self.lib_error = Some(format!("导出失败：{}", e)),
                    }
                }
            }
            Some(Purpose::AttachFiles) => {
                if let Some(node_id) = self.selected {
                    self.add_attachment(node_id, &path);
                }
            }
            Some(Purpose::SaveAttachment) => {
                if let Some(blob_id) = self.pending_blob.take() {
                    if let Some(bytes) = self.lib.as_ref().and_then(|l| l.blob_bytes(blob_id)) {
                        match std::fs::write(&path, bytes) {
                            Ok(_) => self.set_status(&format!("已保存到 {}", path.display())),
                            Err(e) => self.lib_error = Some(format!("保存失败：{}", e)),
                        }
                    }
                }
            }
            None => {}
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = dropped.into_iter().filter_map(|f| f.path).collect();
        for path in paths {
            // 拖入 .docx 直接按 Word 导入，而不是当成附件
            if path.extension().map(|e| e.eq_ignore_ascii_case("docx")).unwrap_or(false)
                && path.is_file()
            {
                let parent = self
                    .selected
                    .and_then(|id| self.lib.as_ref().and_then(|l| l.nodes.get(&id)))
                    .map(|n| if n.is_note() { n.parent } else { Some(n.id) })
                    .unwrap_or(None);
                self.import_docx(&path, parent);
                continue;
            }
            if path.extension().map(|e| e == "md" || e == "markdown" || e == "txt").unwrap_or(false)
                && path.is_file()
                && self.selected.is_none()
            {
                if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.import_markdown(&path, None);
                }
                continue;
            }
            if let Some(node_id) = self.selected {
                let is_note = self
                    .lib
                    .as_ref()
                    .and_then(|l| l.nodes.get(&node_id))
                    .map(|n| n.is_note())
                    .unwrap_or(false);
                if is_note {
                    self.add_attachment(node_id, &path);
                } else if let Some(lib) = self.lib.as_mut() {
                    let _ = lib.import_markdown(&path, Some(node_id));
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let (new_note, new_folder, save, find, rename, bold, italic, v1, v2, v3) =
            ctx.input(|i| {
                let cmd = i.modifiers.command;
                let shift = i.modifiers.shift;
                (
                    cmd && !shift && i.key_pressed(egui::Key::N),
                    cmd && shift && i.key_pressed(egui::Key::N),
                    cmd && i.key_pressed(egui::Key::S),
                    cmd && i.key_pressed(egui::Key::F),
                    i.key_pressed(egui::Key::F2),
                    cmd && i.key_pressed(egui::Key::B),
                    cmd && i.key_pressed(egui::Key::I),
                    cmd && i.key_pressed(egui::Key::Num1),
                    cmd && i.key_pressed(egui::Key::Num2),
                    cmd && i.key_pressed(egui::Key::Num3),
                )
            });

        if new_note {
            let parent = self.root_for_new();
            self.apply(Act::NewNote(parent), ctx);
        }
        if new_folder {
            let parent = self.root_for_new();
            self.apply(Act::NewFolder(parent), ctx);
        }
        if save {
            self.flush();
            self.set_status("已保存");
        }
        if find {
            self.query.clear();
            self.refresh_search();
        }
        if rename {
            if let Some(id) = self.selected {
                self.apply(Act::Rename(id), ctx);
            }
        }
        if bold {
            self.wrap_selection("**", "**", "粗体文字");
        }
        if italic {
            self.wrap_selection("*", "*", "斜体文字");
        }
        if v1 {
            self.view = ViewMode::Edit;
        }
        if v2 {
            self.view = ViewMode::Split;
        }
        if v3 {
            self.view = ViewMode::Preview;
        }
    }

    /// 用标记包裹选中的文字（无选中则插入占位文字）
    fn wrap_selection(&mut self, prefix: &str, suffix: &str, placeholder: &str) {
        if self.view == ViewMode::Preview {
            return;
        }
        let chars: Vec<char> = self.draft.chars().collect();
        let (a, b) = match self.sel_range {
            Some((a, b)) if a <= chars.len() && b <= chars.len() => (a.min(b), a.max(b)),
            _ => (chars.len(), chars.len()),
        };
        let selected: String = chars[a..b].iter().collect();
        let inner = if selected.is_empty() {
            placeholder.to_string()
        } else {
            selected
        };
        let mut new_text = String::new();
        new_text.extend(&chars[..a]);
        new_text.push_str(prefix);
        new_text.push_str(&inner);
        new_text.push_str(suffix);
        new_text.extend(&chars[b..]);
        self.draft = new_text;
        self.dirty = true;
        self.sel_range = Some((a + prefix.chars().count(), a + prefix.chars().count() + inner.chars().count()));
    }

    /// 在光标位置插入一段文本（表格/列表骨架）
    fn insert_at_cursor(&mut self, text: &str) {
        let chars: Vec<char> = self.draft.chars().collect();
        let at = self
            .sel_range
            .map(|(a, _)| a.min(chars.len()))
            .unwrap_or(chars.len());
        let mut new_text: Vec<char> = Vec::with_capacity(chars.len() + text.chars().count());
        new_text.extend(&chars[..at]);
        new_text.extend(text.chars());
        new_text.extend(&chars[at..]);
        self.draft = new_text.into_iter().collect();
        self.dirty = true;
        let end = at + text.chars().count();
        self.sel_range = Some((end, end));
    }
}

impl eframe::App for InkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        if self.dirty && now - self.last_change > 0.6 {
            self.flush();
        }

        self.handle_shortcuts(ctx);
        self.handle_drops(ctx);
        self.top_bar(ctx);
        self.status_bar(ctx);
        self.tree_panel(ctx);
        self.editor_panel(ctx);
        self.dialogs(ctx);
        self.handle_picker(ctx);

        if self.dirty {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        if now - self.status_at > 6.0 && !self.status.is_empty() {
            self.status.clear();
        }
        if self.status_at == 0.0 {
            self.status_at = now;
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush();
        self.config.save();
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
    });
    if !dark {
        ctx.style_mut_of(egui::Theme::Light, |style| {
            style.visuals.panel_fill = Color32::from_rgb(250, 250, 252);
        });
    }
}

/// 加载系统中文字体，返回（粗体族名，警告信息）
fn setup_fonts(ctx: &egui::Context) -> (FontFamily, Option<String>) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = find_font(&[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/arphic/uming.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "/System/Library/Fonts/PingFang.ttc",
    ]);
    let bold = find_font(&[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Bold.otf",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Bold.ttc",
        "C:/Windows/Fonts/msyhbd.ttc",
        "C:/Windows/Fonts/simhei.ttf",
    ]);

    let mut warning = None;
    let mut cjk_name: Option<String> = None;
    if let Some((path, data)) = regular {
        fonts
            .font_data
            .insert("cjk".to_owned(), egui::FontData::from_owned(data));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.push("cjk".to_owned());
        }
        if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
            list.push("cjk".to_owned());
        }
        cjk_name = Some("cjk".to_owned());
        let _ = path;
    } else {
        warning = Some("未找到系统中文字体，中文可能显示为方块。可安装 fonts-noto-cjk 后重启。".into());
    }

    let mut strong_list: Vec<String> = Vec::new();
    if let Some((_, data)) = bold {
        fonts
            .font_data
            .insert("cjk-bold".to_owned(), egui::FontData::from_owned(data));
        strong_list.push("cjk-bold".to_owned());
    }
    if let Some(name) = cjk_name {
        strong_list.push(name);
    }
    strong_list.push("Ubuntu-Light".to_owned());
    strong_list.push("Hack".to_owned());

    let strong_family = FontFamily::Name("strong".into());
    fonts.families.insert(strong_family.clone(), strong_list);
    ctx.set_fonts(fonts);
    (strong_family, warning)
}

fn find_font(candidates: &[&str]) -> Option<(PathBuf, Vec<u8>)> {
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            if let Ok(data) = std::fs::read(&p) {
                return Some((p, data));
            }
        }
    }
    // 在常见字体目录里按关键字扫描
    let keywords = ["notosanscjk", "sourcehansans", "wqy", "droidsansfallback", "msyh", "simhei", "uming", "kaiti"];
    for root in ["/usr/share/fonts", "/usr/local/share/fonts"] {
        if let Some(found) = scan_fonts(std::path::Path::new(root), &keywords, 0) {
            return Some(found);
        }
    }
    None
}

fn scan_fonts(dir: &std::path::Path, keywords: &[&str], depth: usize) -> Option<(PathBuf, Vec<u8>)> {
    if depth > 4 {
        return None;
    }
    let rd = std::fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(f) = scan_fonts(&path, keywords, depth + 1) {
                return Some(f);
            }
            continue;
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !(name.ends_with(".ttf") || name.ends_with(".ttc") || name.ends_with(".otf")) {
            continue;
        }
        if keywords.iter().any(|k| name.contains(k)) {
            if let Ok(data) = std::fs::read(&path) {
                return Some((path, data));
            }
        }
    }
    None
}


const DEMO_QUICK: &str = r#"InkBase 是一个 **本地优先** 的树形知识库：左边目录树，右边笔记，所有内容存在一个 `.inkbase` 文件里。

## 三步开始

1. 按 `Ctrl + N` 新建笔记，`Ctrl + Shift + N` 新建文件夹
2. 在编辑区写 Markdown，右侧实时预览
3. 停止输入 0.6 秒自动保存

## 常用操作

- 右键目录树节点：新建子项 / 重命名 / 上移下移 / 标星 / 移入回收站
- 把文件 **直接拖进窗口**，就变成当前笔记的附件
- `Ctrl + F` 同时搜索标题和正文

> 备份方式：把 `.inkbase` 文件拷走即可；也可以「文件 → 整库导出为 Markdown」。

## 表格

| 功能 | 快捷键 |
| --- | --- |
| 新建笔记 | Ctrl + N |
| 搜索 | Ctrl + F |
| 立即保存 | Ctrl + S |
| 编辑 / 分栏 / 预览 | Ctrl + 1 / 2 / 3 |
"#;

const DEMO_MD: &str = r#"## 文字样式

**粗体**、*斜体*、~~删除线~~、`行内代码`、==高亮==

## 列表

- 无序列表
- 第二项

1. 有序列表
2. 第二项

## 引用

> 引用的内容会带一条竖线和浅色背景。

## 代码块

```rust
fn main() {
    println!("hello inkbase");
}
```

## 分割线

---

以上写法在右侧预览里都会实时生效。
"#;

const DEMO_FIRST: &str = r#"在这里开始记录。

- 想法、会议纪要、资料摘录都可以
- 长文用 `#` 分小节，方便自己回看
- 相关笔记放进同一个文件夹
"#;
