//! 内置文件/目录选择器
//! 不依赖 GTK / xdg-desktop-portal，银河麒麟等精简系统上也能正常用

use std::path::{Path, PathBuf};

use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickMode {
    OpenFile,
    OpenFolder,
    OpenAny, // 文件或文件夹都可选（用于 MyBase 导入）
    SaveFile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    OpenLibrary,
    NewLibrary,
    ImportFiles,
    ImportWord,
    ImportMyBase,
    ExportDir,
    AttachFiles,
    SaveAttachment,
}

impl Purpose {
    pub fn title(&self) -> &'static str {
        match self {
            Purpose::OpenLibrary => "打开知识库",
            Purpose::NewLibrary => "新建知识库（输入文件名）",
            Purpose::ImportFiles => "导入 Markdown 文件",
            Purpose::ImportWord => "导入 Word 文档（.docx）",
            Purpose::ImportMyBase => "导入 MyBase 导出数据（OPML / HTML / HTML 目录树）",
            Purpose::ExportDir => "选择导出目录",
            Purpose::AttachFiles => "添加附件",
            Purpose::SaveAttachment => "附件另存为",
        }
    }
}

pub struct Picker {
    pub mode: PickMode,
    pub purpose: Purpose,
    pub cwd: PathBuf,
    pub filename: String,
    pub selected: Option<PathBuf>,
    pub ext_filter: Option<String>,
    pub error: String,
    needs_scroll: bool,
}

pub enum PickerEvent {
    Chosen(Vec<PathBuf>),
    Cancelled,
}

impl Picker {
    pub fn new(mode: PickMode, purpose: Purpose, ext_filter: Option<&str>) -> Self {
        let cwd = home_dir();
        Self {
            mode,
            purpose,
            cwd,
            filename: String::new(),
            selected: None,
            ext_filter: ext_filter.map(|s| s.to_string()),
            error: String::new(),
            needs_scroll: true,
        }
    }

    pub fn with_dir(mut self, dir: PathBuf) -> Self {
        if dir.is_dir() {
            self.cwd = dir;
        }
        self
    }

    pub fn with_name(mut self, name: &str) -> Self {
        self.filename = name.to_string();
        self
    }

    fn matches(&self, path: &Path) -> bool {
        match &self.ext_filter {
            None => true,
            Some(ext) => path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase() == ext.to_lowercase())
                .unwrap_or(false),
        }
    }

    /// 返回 Some(event) 表示选择器已经结束
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PickerEvent> {
        let mut result = None;
        let mut open = true;
        let title = self.purpose.title().to_string();

        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(680.0)
            .default_height(460.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // 路径栏
                ui.horizontal(|ui| {
                    if ui.button("⬆ 上级").clicked() {
                        if let Some(parent) = self.cwd.parent().map(|p| p.to_path_buf()) {
                            self.cwd = parent;
                            self.selected = None;
                            self.needs_scroll = true;
                        }
                    }
                    if ui.button("🏠 主目录").clicked() {
                        self.cwd = home_dir();
                        self.selected = None;
                        self.needs_scroll = true;
                    }
                    if ui.button("🖥 根目录").clicked() {
                        self.cwd = PathBuf::from("/");
                        self.selected = None;
                        self.needs_scroll = true;
                    }
                    ui.label(
                        egui::RichText::new(self.cwd.to_string_lossy().to_string())
                            .monospace()
                            .weak(),
                    );
                });
                ui.separator();

                let list_height = 300.0;
                egui::ScrollArea::vertical()
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut dirs: Vec<PathBuf> = Vec::new();
                        let mut files: Vec<PathBuf> = Vec::new();
                        match std::fs::read_dir(&self.cwd) {
                            Ok(rd) => {
                                for entry in rd.flatten() {
                                    let path = entry.path();
                                    let name = entry.file_name().to_string_lossy().to_string();
                                    if name.starts_with('.') {
                                        continue;
                                    }
                                    if path.is_dir() {
                                        dirs.push(path);
                                    } else if self.mode != PickMode::OpenFolder && self.matches(&path)
                                    {
                                        files.push(path);
                                    }
                                }
                                self.error.clear();
                            }
                            Err(e) => {
                                self.error = format!("无法读取目录：{}", e);
                            }
                        }
                        dirs.sort_by_key(|p| p.file_name().map(|s| s.to_owned()));
                        files.sort_by_key(|p| p.file_name().map(|s| s.to_owned()));

                        for dir in &dirs {
                            let name = dir
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_default();
                            let selected = self.selected.as_deref() == Some(dir.as_path());
                            let label = format!("📁 {}", name);
                            let resp = ui.selectable_label(selected, label);
                            if resp.clicked() {
                                self.selected = Some(dir.clone());
                            }
                            if resp.double_clicked() {
                                self.cwd = dir.clone();
                                self.selected = None;
                                self.needs_scroll = true;
                            }
                        }
                        for file in &files {
                            let name = file
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_default();
                            let selected = self.selected.as_deref() == Some(file.as_path());
                            let resp = ui.selectable_label(selected, format!("📄 {}", name));
                            if resp.clicked() {
                                self.selected = Some(file.clone());
                                if self.mode != PickMode::SaveFile {
                                    self.filename = name;
                                }
                            }
                            if resp.double_clicked() && self.mode == PickMode::OpenFile {
                                result = Some(PickerEvent::Chosen(vec![file.clone()]));
                            }
                        }
                        if dirs.is_empty() && files.is_empty() {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("（空目录）").weak());
                        }
                    });

                if !self.error.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(200, 80, 60), self.error.as_str());
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if self.mode == PickMode::SaveFile {
                        ui.label("文件名：");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.filename)
                                .desired_width(320.0)
                                .hint_text("输入文件名"),
                        );
                        if let Some(ext) = &self.ext_filter {
                            ui.label(egui::RichText::new(format!(".{}", ext)).weak());
                        }
                    } else if let Some(sel) = &self.selected {
                        ui.label(
                            egui::RichText::new(sel.to_string_lossy().to_string())
                                .monospace()
                                .weak(),
                        );
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let confirm_text = match self.mode {
                        PickMode::OpenFile => "打开",
                        PickMode::OpenFolder => "选择此目录",
                        PickMode::OpenAny => "导入此项",
                        PickMode::SaveFile => "保存",
                    };
                    if ui.button(confirm_text).clicked() {
                        match self.mode {
                            PickMode::OpenFolder => {
                                result = Some(PickerEvent::Chosen(vec![self.cwd.clone()]));
                            }
                            PickMode::OpenAny => {
                                if let Some(sel) = self.selected.clone() {
                                    result = Some(PickerEvent::Chosen(vec![sel]));
                                } else {
                                    self.error = "请先选中一个文件或文件夹".into();
                                }
                            }
                            PickMode::SaveFile => {
                                let name = self.filename.trim();
                                if name.is_empty() {
                                    self.error = "请输入文件名".into();
                                } else {
                                    let mut p = self.cwd.join(name);
                                    if let Some(ext) = &self.ext_filter {
                                        if p.extension().is_none() {
                                            p.set_extension(ext);
                                        }
                                    }
                                    result = Some(PickerEvent::Chosen(vec![p]));
                                }
                            }
                            PickMode::OpenFile => {
                                if let Some(sel) = self.selected.clone() {
                                    if sel.is_dir() {
                                        self.cwd = sel;
                                        self.selected = None;
                                    } else {
                                        result = Some(PickerEvent::Chosen(vec![sel]));
                                    }
                                }
                            }
                        }
                    }
                    if ui.button("取消").clicked() {
                        result = Some(PickerEvent::Cancelled);
                    }
                    if self.purpose == Purpose::ImportFiles {
                        ui.separator();
                        ui.label(
                            egui::RichText::new("提示：也可以直接把文件拖进窗口")
                                .small()
                                .weak(),
                        );
                    }
                });
            });

        if !open && result.is_none() {
            result = Some(PickerEvent::Cancelled);
        }
        result
    }
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    if let Ok(h) = std::env::var("USERPROFILE") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from(".")
}
