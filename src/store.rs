//! 数据层：单文件知识库（redb 嵌入式数据库）
//!
//! 库文件结构（单个 `.inkbase` 文件）：
//!   nodes      节点树（文件夹 / 笔记），JSON 序列化
//!   blobs      附件二进制
//!   blob_meta  附件元信息（文件名、大小）
//!   meta       库级信息（标题、id 计数器）

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

const NODES: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("nodes");
const BLOBS: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("blobs");
const BLOB_META: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("blob_meta");
const META: TableDefinition<'static, &'static str, &'static [u8]> = TableDefinition::new("meta");

pub type Result<T> = std::result::Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Folder,
    Note,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Node {
    pub id: u64,
    pub parent: Option<u64>,
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub attachments: Vec<u64>,
}

impl Node {
    pub fn is_note(&self) -> bool {
        self.kind == Kind::Note
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BlobMeta {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub added: i64,
}

pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}

pub struct Library {
    pub path: PathBuf,
    pub title: String,
    pub nodes: HashMap<u64, Node>,
    next_id: u64,
    db: Database,
}

impl Library {
    /// 打开或新建一个库文件
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
        }
        let db = Database::create(&path).map_err(err)?;

        let mut nodes: HashMap<u64, Node> = HashMap::new();
        let mut max_id = 0u64;
        let mut title = String::new();

        {
            let rtxn = db.begin_read().map_err(err)?;
            // 首次打开时表还不存在，忽略错误
            if let Ok(table) = rtxn.open_table(NODES) {
                for item in table.iter().map_err(err)? {
                    let (k, v) = item.map_err(err)?;
                    let id = k.value();
                    max_id = max_id.max(id);
                    if let Ok(node) = serde_json::from_slice::<Node>(v.value()) {
                        nodes.insert(id, node);
                    }
                }
            }
            if let Ok(table) = rtxn.open_table(META) {
                if let Ok(Some(v)) = table.get("next_id") {
                    if let Ok(n) = serde_json::from_slice::<u64>(v.value()) {
                        max_id = max_id.max(n.saturating_sub(1));
                    }
                }
                if let Ok(Some(v)) = table.get("title") {
                    if let Ok(t) = serde_json::from_slice::<String>(v.value()) {
                        title = t;
                    }
                }
            }
        }

        if title.is_empty() {
            title = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "我的知识库".into());
        }

        Ok(Self {
            path,
            title,
            nodes,
            next_id: max_id + 1,
            db,
        })
    }

    pub fn count_notes(&self) -> usize {
        self.nodes.values().filter(|n| n.is_note() && !n.deleted).count()
    }

    fn persist_node(&self, node: &Node) -> Result<()> {
        let bytes = serde_json::to_vec(node).map_err(err)?;
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut table = wtxn.open_table(NODES).map_err(err)?;
            table.insert(node.id, bytes.as_slice()).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;
        Ok(())
    }

    fn forget_node(&self, id: u64) -> Result<()> {
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut table = wtxn.open_table(NODES).map_err(err)?;
            table.remove(id).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;
        Ok(())
    }

    fn persist_meta(&self, key: &'static str, value: &[u8]) -> Result<()> {
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut table = wtxn.open_table(META).map_err(err)?;
            table.insert(key, value).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;
        Ok(())
    }

    pub fn create_node(&mut self, parent: Option<u64>, kind: Kind, title: &str) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let order = self.next_order(parent);
        let ts = now();
        let node = Node {
            id,
            parent,
            kind,
            title: title.to_string(),
            body: String::new(),
            order,
            created: ts,
            updated: ts,
            starred: false,
            deleted: false,
            attachments: Vec::new(),
        };
        self.persist_node(&node)?;
        self.nodes.insert(id, node);
        let counter = serde_json::to_vec(&self.next_id).map_err(err)?;
        let _ = self.persist_meta("next_id", &counter);
        Ok(id)
    }

    fn next_order(&self, parent: Option<u64>) -> i64 {
        self.nodes
            .values()
            .filter(|n| n.parent == parent && !n.deleted)
            .map(|n| n.order)
            .max()
            .unwrap_or(-1)
            + 1
    }

    pub fn save_node(&mut self, node: Node) -> Result<()> {
        self.persist_node(&node)?;
        self.nodes.insert(node.id, node);
        Ok(())
    }

    /// 保存正文（同时刷新更新时间）
    pub fn save_body(&mut self, id: u64, body: &str) -> Result<()> {
        if let Some(node) = self.nodes.get_mut(&id) {
            if node.body != body {
                node.body = body.to_string();
                node.updated = now();
                let snapshot = node.clone();
                self.persist_node(&snapshot)?;
            }
        }
        Ok(())
    }

    pub fn children(&self, parent: Option<u64>) -> Vec<u64> {
        let mut list: Vec<&Node> = self
            .nodes
            .values()
            .filter(|n| n.parent == parent && !n.deleted)
            .collect();
        list.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.title.cmp(&b.title)));
        list.into_iter().map(|n| n.id).collect()
    }

    pub fn deleted_nodes(&self) -> Vec<u64> {
        let mut list: Vec<&Node> = self.nodes.values().filter(|n| n.deleted).collect();
        list.sort_by(|a, b| b.updated.cmp(&a.updated));
        list.into_iter().map(|n| n.id).collect()
    }

    /// 含已删除节点的子项列表（回收站恢复/彻底删除时用）
    fn children_any(&self, parent: Option<u64>) -> Vec<u64> {
        let mut list: Vec<&Node> = self.nodes.values().filter(|n| n.parent == parent).collect();
        list.sort_by(|a, b| a.order.cmp(&b.order));
        list.into_iter().map(|n| n.id).collect()
    }

    /// 整棵子树（不跳过已删除节点，否则恢复/彻底删除会漏掉子项）
    pub fn subtree(&self, id: u64) -> Vec<u64> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            let cur = out[i];
            for child in self.children_any(Some(cur)) {
                out.push(child);
            }
            i += 1;
        }
        out
    }

    /// 软删除：标记自身与全部子孙
    pub fn trash(&mut self, id: u64) -> Result<()> {
        for nid in self.subtree(id) {
            if let Some(node) = self.nodes.get_mut(&nid) {
                node.deleted = true;
                node.updated = now();
                let snapshot = node.clone();
                self.persist_node(&snapshot)?;
            }
        }
        Ok(())
    }

    /// 从回收站恢复（同时恢复所有子孙）
    pub fn restore(&mut self, id: u64) -> Result<()> {
        for nid in self.subtree(id) {
            if let Some(node) = self.nodes.get_mut(&nid) {
                node.deleted = false;
                let snapshot = node.clone();
                self.persist_node(&snapshot)?;
            }
        }
        Ok(())
    }

    /// 彻底删除
    pub fn purge(&mut self, id: u64) -> Result<()> {
        for nid in self.subtree(id) {
            self.forget_node(nid)?;
            self.nodes.remove(&nid);
        }
        Ok(())
    }

    pub fn move_node(&mut self, id: u64, new_parent: Option<u64>) -> Result<()> {
        let next_order = self
            .nodes
            .values()
            .filter(|n| n.parent == new_parent && !n.deleted && n.id != id)
            .map(|n| n.order)
            .max()
            .unwrap_or(-1)
            + 1;
        if let Some(node) = self.nodes.get_mut(&id) {
            if node.parent == new_parent {
                return Ok(());
            }
            node.parent = new_parent;
            node.order = next_order;
            let snapshot = node.clone();
            self.persist_node(&snapshot)?;
        }
        Ok(())
    }

    /// 同级上移 / 下移
    pub fn reorder(&mut self, id: u64, delta: i64) -> Result<()> {
        let parent = match self.nodes.get(&id) {
            Some(n) => n.parent,
            None => return Ok(()),
        };
        let mut siblings = self.children(parent);
        let pos = match siblings.iter().position(|x| *x == id) {
            Some(p) => p as i64,
            None => return Ok(()),
        };
        let target = pos + delta;
        if target < 0 || target as usize >= siblings.len() {
            return Ok(());
        }
        siblings.swap(pos as usize, target as usize);
        for (idx, nid) in siblings.into_iter().enumerate() {
            if let Some(node) = self.nodes.get_mut(&nid) {
                if node.order != idx as i64 {
                    node.order = idx as i64;
                    let snapshot = node.clone();
                    self.persist_node(&snapshot)?;
                }
            }
        }
        Ok(())
    }

    /// 搜索标题与正文
    pub fn search(&self, query: &str) -> Vec<(u64, String, String)> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for node in self.nodes.values() {
            if node.deleted || !node.is_note() {
                continue;
            }
            let title_l = node.title.to_lowercase();
            let body_l = node.body.to_lowercase();
            if title_l.contains(&q) || body_l.contains(&q) {
                let snippet = make_snippet(&node.body, &q);
                hits.push((node.id, node.title.clone(), snippet));
            }
        }
        hits.sort_by(|a, b| a.1.cmp(&b.1));
        hits
    }

    // ---------- 附件 ----------

    pub fn add_blob(&mut self, name: &str, bytes: &[u8]) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut blobs = wtxn.open_table(BLOBS).map_err(err)?;
            blobs.insert(id, bytes).map_err(err)?;
            let mut metas = wtxn.open_table(BLOB_META).map_err(err)?;
            let meta = BlobMeta {
                id,
                name: name.to_string(),
                size: bytes.len() as u64,
                added: now(),
            };
            let json = serde_json::to_vec(&meta).map_err(err)?;
            metas.insert(id, json.as_slice()).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;
        let counter = serde_json::to_vec(&self.next_id).map_err(err)?;
        let _ = self.persist_meta("next_id", &counter);
        Ok(id)
    }

    pub fn blob_meta(&self, id: u64) -> Option<BlobMeta> {
        let rtxn = self.db.begin_read().ok()?;
        let table = rtxn.open_table(BLOB_META).ok()?;
        let v = table.get(id).ok()??;
        serde_json::from_slice(v.value()).ok()
    }

    pub fn blob_bytes(&self, id: u64) -> Option<Vec<u8>> {
        let rtxn = self.db.begin_read().ok()?;
        let table = rtxn.open_table(BLOBS).ok()?;
        let v = table.get(id).ok()??;
        Some(v.value().to_vec())
    }

    pub fn remove_blob(&mut self, id: u64) -> Result<()> {
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut blobs = wtxn.open_table(BLOBS).map_err(err)?;
            blobs.remove(id).map_err(err)?;
            let mut metas = wtxn.open_table(BLOB_META).map_err(err)?;
            metas.remove(id).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;
        Ok(())
    }

    // ---------- 导入 / 导出 ----------

    /// 把整库导出为 Markdown 目录（保留树结构）
    pub fn export_markdown(&self, dir: &Path) -> Result<usize> {
        std::fs::create_dir_all(dir).map_err(err)?;
        let att_dir = dir.join("_attachments");
        let mut count = 0;
        self.export_children(None, dir, &att_dir, &mut count)?;
        Ok(count)
    }

    fn export_children(
        &self,
        parent: Option<u64>,
        dir: &Path,
        att_dir: &Path,
        count: &mut usize,
    ) -> Result<()> {
        for id in self.children(parent) {
            let node = match self.nodes.get(&id) {
                Some(n) => n,
                None => continue,
            };
            let safe = sanitize(&node.title, if node.is_note() { "未命名" } else { "未命名文件夹" });
            match node.kind {
                Kind::Folder => {
                    let sub = dir.join(&safe);
                    std::fs::create_dir_all(&sub).map_err(err)?;
                    self.export_children(Some(id), &sub, att_dir, count)?;
                }
                Kind::Note => {
                    let file = unique_path(dir, &safe, "md");
                    let mut text = String::new();
                    text.push_str(&format!("# {}\n\n", node.title));
                    text.push_str(&node.body);
                    if !node.attachments.is_empty() {
                        text.push_str("\n\n## 附件\n\n");
                        std::fs::create_dir_all(att_dir).map_err(err)?;
                        for bid in &node.attachments {
                            if let (Some(meta), Some(bytes)) =
                                (self.blob_meta(*bid), self.blob_bytes(*bid))
                            {
                                let fname = format!("{}_{}", bid, sanitize(&meta.name, "file"));
                                let target = att_dir.join(&fname);
                                std::fs::write(&target, &bytes).map_err(err)?;
                                text.push_str(&format!("- [{}](_attachments/{})\n", meta.name, fname));
                            }
                        }
                    }
                    std::fs::write(&file, text).map_err(err)?;
                    *count += 1;
                }
            }
        }
        Ok(())
    }

    /// 导入 Markdown 文件到指定文件夹下
    pub fn import_markdown(&mut self, path: &Path, parent: Option<u64>) -> Result<u64> {
        let raw = std::fs::read(path).map_err(err)?;
        let text = String::from_utf8_lossy(&raw).to_string();
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "导入的笔记".into());
        let id = self.create_node(parent, Kind::Note, &stem)?;
        if let Some(node) = self.nodes.get_mut(&id) {
            node.body = text;
            node.updated = now();
            let snapshot = node.clone();
            self.persist_node(&snapshot)?;
        }
        Ok(id)
    }
}

/// 生成搜索片段（命中位置前后若干字符）
fn make_snippet(body: &str, q_lower: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    let lower = body.to_lowercase();
    let pos = match lower.find(q_lower) {
        Some(p) => p,
        None => return body.chars().take(80).collect(),
    };
    let chars: Vec<char> = body.chars().collect();
    let char_pos = lower[..pos].chars().count();
    let start = char_pos.saturating_sub(30);
    let end = (char_pos + 70).min(chars.len());
    let mut s = String::new();
    if start > 0 {
        s.push('…');
    }
    s.extend(&chars[start..end]);
    if end < chars.len() {
        s.push('…');
    }
    s.replace('\n', " ")
}

pub fn sanitize(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r' | '\t' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{}.{}", stem, ext));
    let mut i = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{}-{}.{}", stem, i, ext));
        i += 1;
    }
    candidate
}

pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{} B", bytes)
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

pub fn fmt_time(ts: i64) -> String {
    if ts <= 0 {
        return "-".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".into())
}


/// 自检：验证存储 / 搜索 / 附件 / 导出 / 回收站 全链路
/// 用 `inkbase --selftest` 运行，不启动界面
pub fn selftest() -> Result<String> {
    let dir = std::env::temp_dir().join("inkbase-selftest");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(err)?;
    let lib_path = dir.join("t.inkbase");

    let mut lib = Library::open(&lib_path)?;
    let folder = lib.create_node(None, Kind::Folder, "资料")?;
    let note = lib.create_node(Some(folder), Kind::Note, "第一篇")?;
    lib.save_body(note, "这是一段测试正文，包含关键词 麒麟 和 知识库。")?;
    let note2 = lib.create_node(None, Kind::Note, "第二篇")?;
    lib.save_body(note2, "另一条笔记")?;

    let hits = lib.search("麒麟");
    if hits.len() != 1 || hits[0].0 != note {
        return Err(format!("搜索异常：{:?}", hits.len()));
    }

    let blob = lib.add_blob("readme.txt", b"hello attachment")?;
    let back = lib.blob_bytes(blob).ok_or("附件读取失败")?;
    if back != b"hello attachment" {
        return Err("附件内容不一致".into());
    }
    if let Some(n) = lib.nodes.get_mut(&note) {
        n.attachments.push(blob);
        let snap = n.clone();
        lib.save_node(snap)?;
    }

    let out = dir.join("export");
    let count = lib.export_markdown(&out)?;
    if count != 2 {
        return Err(format!("导出条数异常：{}", count));
    }
    if !out.join("资料").join("第一篇.md").exists() {
        return Err("导出目录结构不对".into());
    }

    lib.trash(folder)?;
    if !lib.nodes.get(&note).map(|n| n.deleted).unwrap_or(false) {
        return Err("回收站标记异常（子笔记没被一起移入）".into());
    }
    if lib.children(None).contains(&folder) {
        return Err("回收站过滤异常（已删除的还显示在树上）".into());
    }
    lib.restore(folder)?;
    lib.purge(note2)?;
    if lib.nodes.contains_key(&note2) {
        return Err("彻底删除失败".into());
    }

    let size = std::fs::metadata(&lib_path).map(|m| m.len()).unwrap_or(0);
    drop(lib); // 释放库文件锁，才能重新打开

    let reopen = Library::open(&lib_path)?;
    if reopen.count_notes() != 1 {
        return Err("重新打开后数据不一致".into());
    }
    drop(reopen);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(format!(
        "自检通过：节点树 / 正文 / 搜索 / 附件 / 导出 / 回收站 / 持久化 均正常（库文件 {} 字节）",
        size
    ))
}
