//! 数据层：单文件知识库（redb 嵌入式数据库）
//!
//! 库文件结构（单个 `.inkbase` 文件）：
//!   nodes      节点树（文件夹 / 笔记），JSON 序列化
//!   blobs      附件二进制
//!   blob_meta  附件元信息（文件名、大小）
//!   meta       库级信息（标题、id 计数器；加密时还有 kdf/dek/check）
//!
//! 加密是可选的：开启后 nodes / blobs / blob_meta / 标题都以密文写入，
//! 只有 kdf / dek / check 三个元数据是明文（分别存放派生参数、被包裹的
//! 数据密钥、密码校验块），库文件本身仍是合法的 redb 文件。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

use crate::crypto::{KdfParams, Vault};

const NODES: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("nodes");
const BLOBS: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("blobs");
const BLOB_META: TableDefinition<'static, u64, &'static [u8]> = TableDefinition::new("blob_meta");
const META: TableDefinition<'static, &'static str, &'static [u8]> = TableDefinition::new("meta");

/// 打开加密库但没给密码时的错误前缀，UI 据此弹出解锁框
pub const NEED_PASSWORD: &str = "NEED_PASSWORD";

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
    #[serde(default)]
    pub tags: Vec<String>,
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
    vault: Option<Vault>,
}

/// 打开前的探测结果：只读元数据，不加载正文
pub struct LibProbe {
    pub encrypted: bool,
    pub file_bytes: u64,
}

fn seal_opt(vault: Option<&Vault>, plain: &[u8]) -> Result<Vec<u8>> {
    match vault {
        Some(v) => v.seal(plain),
        None => Ok(plain.to_vec()),
    }
}

fn open_opt(vault: Option<&Vault>, data: &[u8]) -> Result<Vec<u8>> {
    match vault {
        Some(v) => v.open(data),
        None => Ok(data.to_vec()),
    }
}

impl Library {
    /// 判断库文件是否加密（不打开、不加锁太久）
    pub fn probe(path: impl AsRef<Path>) -> Result<LibProbe> {
        let path = path.as_ref();
        let file_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if !path.exists() || file_bytes == 0 {
            return Ok(LibProbe {
                encrypted: false,
                file_bytes: 0,
            });
        }
        let db = Database::open(path).map_err(|e| format!("不是有效的 InkBase 库：{}", e))?;
        let encrypted = {
            let rtxn = db.begin_read().map_err(err)?;
            match rtxn.open_table(META) {
                Ok(t) => matches!(t.get("kdf"), Ok(Some(_))),
                Err(_) => false,
            }
        };
        Ok(LibProbe {
            encrypted,
            file_bytes,
        })
    }

    /// 打开或新建一个库文件（明文库）
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_password(path, None)
    }

    /// 打开或新建一个库文件；加密库必须提供正确密码
    pub fn open_with_password(path: impl AsRef<Path>, password: Option<&str>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
        }
        let db = Database::create(&path).map_err(err)?;

        // 1) 先读明文元数据，判断是否需要密码
        let mut kdf: Option<KdfParams> = None;
        let mut wrapped: Option<Vec<u8>> = None;
        let mut check: Option<Vec<u8>> = None;
        {
            let rtxn = db.begin_read().map_err(err)?;
            if let Ok(table) = rtxn.open_table(META) {
                if let Ok(Some(v)) = table.get("kdf") {
                    kdf = serde_json::from_slice(v.value()).ok();
                }
                if let Ok(Some(v)) = table.get("dek") {
                    wrapped = Some(v.value().to_vec());
                }
                if let Ok(Some(v)) = table.get("check") {
                    check = Some(v.value().to_vec());
                }
            }
        }

        let vault = match (kdf, wrapped) {
            (Some(p), Some(w)) => {
                let pw = match password {
                    Some(pw) => pw,
                    None => return Err(NEED_PASSWORD.to_string()),
                };
                let v = Vault::unlock(pw, &p, &w)?;
                if let Some(c) = &check {
                    if !v.verify_check(c) {
                        return Err("密码错误".into());
                    }
                }
                Some(v)
            }
            _ => None,
        };
        let vault_ref = vault.as_ref();

        // 2) 加载节点树（密文逐条解密）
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
                    let raw = open_opt(vault_ref, v.value())?;
                    if let Ok(node) = serde_json::from_slice::<Node>(&raw) {
                        nodes.insert(id, node);
                    }
                }
            }
            if let Ok(table) = rtxn.open_table(META) {
                if let Ok(Some(v)) = table.get("next_id") {
                    let raw = open_opt(vault_ref, v.value())?;
                    if let Ok(n) = serde_json::from_slice::<u64>(&raw) {
                        max_id = max_id.max(n.saturating_sub(1));
                    }
                }
                if let Ok(Some(v)) = table.get("title") {
                    let raw = open_opt(vault_ref, v.value())?;
                    if let Ok(t) = serde_json::from_slice::<String>(&raw) {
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
            vault,
        })
    }

    /// 当前库是否已加密
    pub fn is_encrypted(&self) -> bool {
        self.vault.is_some()
    }

    fn enc(&self, plain: &[u8]) -> Result<Vec<u8>> {
        seal_opt(self.vault.as_ref(), plain)
    }

    fn dec(&self, data: &[u8]) -> Result<Vec<u8>> {
        open_opt(self.vault.as_ref(), data)
    }

    pub fn count_notes(&self) -> usize {
        self.nodes.values().filter(|n| n.is_note() && !n.deleted).count()
    }

    fn persist_node(&self, node: &Node) -> Result<()> {
        let json = serde_json::to_vec(node).map_err(err)?;
        let bytes = self.enc(&json)?;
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
        let bytes = self.enc(value)?;
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut table = wtxn.open_table(META).map_err(err)?;
            table.insert(key, bytes.as_slice()).map_err(err)?;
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
            tags: Vec::new(),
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
        let enc_bytes = self.enc(bytes)?;
        let meta = BlobMeta {
            id,
            name: name.to_string(),
            size: bytes.len() as u64,
            added: now(),
        };
        let meta_json = serde_json::to_vec(&meta).map_err(err)?;
        let enc_meta = self.enc(&meta_json)?;
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut blobs = wtxn.open_table(BLOBS).map_err(err)?;
            blobs.insert(id, enc_bytes.as_slice()).map_err(err)?;
            let mut metas = wtxn.open_table(BLOB_META).map_err(err)?;
            metas.insert(id, enc_meta.as_slice()).map_err(err)?;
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
        let raw = self.dec(v.value()).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn blob_bytes(&self, id: u64) -> Option<Vec<u8>> {
        let rtxn = self.db.begin_read().ok()?;
        let table = rtxn.open_table(BLOBS).ok()?;
        let v = table.get(id).ok()??;
        self.dec(v.value()).ok()
    }

    /// 库里全部附件 id（含孤儿附件）
    pub fn blob_ids(&self) -> Vec<u64> {
        let rtxn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let table = match rtxn.open_table(BLOBS) {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let mut ids = Vec::new();
        if let Ok(iter) = table.iter() {
            for item in iter.flatten() {
                ids.push(item.0.value());
            }
        }
        ids.sort_unstable();
        ids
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

    /// 把 MyBase 导出解析出的节点树批量落库。
    /// 返回 (新建文件夹数, 新建笔记数, 导入图片数)。
    pub fn import_tree(
        &mut self,
        nodes: &[crate::mybase::ImportNode],
        parent: Option<u64>,
    ) -> Result<(usize, usize, usize)> {
        let mut folders = 0usize;
        let mut notes = 0usize;
        let mut images = 0usize;
        self.import_tree_inner(nodes, parent, &mut folders, &mut notes, &mut images)?;
        Ok((folders, notes, images))
    }

    fn import_tree_inner(
        &mut self,
        nodes: &[crate::mybase::ImportNode],
        parent: Option<u64>,
        folders: &mut usize,
        notes: &mut usize,
        images: &mut usize,
    ) -> Result<()> {
        for src in nodes {
            let kind = if src.is_folder { Kind::Folder } else { Kind::Note };
            let id = self.create_node(parent, kind, &src.title)?;
            if kind == Kind::Folder {
                *folders += 1;
            } else {
                *notes += 1;
            }

            // 图片存成附件，正文里的 ![](文件名) 改成 ![](blob:id)
            let mut body = src.body.clone();
            let mut blob_ids = Vec::new();
            for (name, bytes) in &src.images {
                let bid = self.add_blob(name, bytes)?;
                *images += 1;
                blob_ids.push(bid);
                body = body
                    .replace(&format!("![]({})", name), &format!("![](blob:{})", bid))
                    .replace(&format!("![{}]({})", name, name), &format!("![{}](blob:{})", name, bid));
            }
            if let Some(node) = self.nodes.get_mut(&id) {
                node.body = body;
                node.attachments = blob_ids;
                node.updated = now();
                let snap = node.clone();
                self.persist_node(&snap)?;
            }
            self.import_tree_inner(&src.children, Some(id), folders, notes, images)?;
        }
        Ok(())
    }

    // ---------- 标签 ----------

    /// 设置节点的标签（自动去空白、去重、去空串）
    pub fn set_tags(&mut self, id: u64, tags: Vec<String>) -> Result<()> {
        let clean: Vec<String> = {
            let mut seen = std::collections::HashSet::new();
            tags.into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .filter(|t| seen.insert(t.clone()))
                .collect()
        };
        if let Some(node) = self.nodes.get_mut(&id) {
            node.tags = clean;
            node.updated = now();
            let snap = node.clone();
            self.persist_node(&snap)?;
        }
        Ok(())
    }

    /// 全库标签 -> 笔记数（按数量降序，再按名称）
    pub fn all_tags(&self) -> Vec<(String, usize)> {
        let mut map: HashMap<String, usize> = HashMap::new();
        for n in self.nodes.values().filter(|n| !n.deleted) {
            for t in &n.tags {
                *map.entry(t.clone()).or_insert(0) += 1;
            }
        }
        let mut out: Vec<(String, usize)> = map.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// 搜索正文/标题，同时可按标签过滤（tag 为空表示不过滤）
    pub fn search_tagged(&self, query: &str, tag: Option<&str>) -> Vec<(u64, String, String)> {
        let mut hits = if query.trim().is_empty() {
            Vec::new()
        } else {
            self.search(query)
        };
        if let Some(tag) = tag.filter(|t| !t.is_empty()) {
            hits.retain(|(id, _, _)| {
                self.nodes
                    .get(id)
                    .map(|n| n.tags.iter().any(|t| t == tag))
                    .unwrap_or(false)
            });
        } else if query.trim().is_empty() {
            // 只按标签筛选：列出带该标签的节点
            hits = self
                .nodes
                .values()
                .filter(|n| !n.deleted && n.is_note())
                .filter(|n| n.tags.iter().any(|t| Some(t.as_str()) == tag))
                .map(|n| (n.id, n.title.clone(), String::new()))
                .collect();
        }
        hits
    }

    // ---------- 统计与压缩整理 ----------

    pub fn stats(&self) -> Stats {
        let notes = self
            .nodes
            .values()
            .filter(|n| n.is_note() && !n.deleted)
            .count();
        let folders = self
            .nodes
            .values()
            .filter(|n| !n.is_note() && !n.deleted)
            .count();
        let trash = self.nodes.values().filter(|n| n.deleted).count();
        let mut blobs = 0usize;
        let mut blob_bytes = 0u64;
        if let Ok(rtxn) = self.db.begin_read() {
            if let Ok(table) = rtxn.open_table(BLOB_META) {
                if let Ok(iter) = table.iter() {
                    for item in iter.flatten() {
                        blobs += 1;
                        if let Ok(raw) = self.dec(item.1.value()) {
                            if let Ok(m) = serde_json::from_slice::<BlobMeta>(&raw) {
                                blob_bytes += m.size;
                            }
                        }
                    }
                }
            }
        }
        let file_bytes = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        Stats {
            notes,
            folders,
            trash,
            blobs,
            blob_bytes,
            file_bytes,
            encrypted: self.vault.is_some(),
        }
    }

    /// 压缩整理：可选清空回收站、清理无主附件，然后真空压缩数据库文件。
    /// 全过程由 redb 事务保护，失败不会损坏库。
    pub fn tidy(&mut self, clear_trash: bool, drop_orphans: bool) -> Result<TidyReport> {
        let before = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);

        let mut trash_removed = 0usize;
        if clear_trash {
            let ids: Vec<u64> = self
                .nodes
                .values()
                .filter(|n| n.deleted)
                .map(|n| n.id)
                .collect();
            trash_removed = ids.len();
            for id in ids {
                self.forget_node(id)?;
                self.nodes.remove(&id);
            }
        }

        let mut orphans_removed = 0usize;
        let mut orphans_bytes = 0u64;
        if drop_orphans {
            let mut used: HashSet<u64> = self
                .nodes
                .values()
                .flat_map(|n| n.attachments.iter().copied())
                .collect();
            // 正文里的 ![](blob:N) / inkbase://blob/N 也算被引用，
            // 否则内嵌图片会在压缩整理时被误删
            for node in self.nodes.values() {
                for needle in ["blob:", "inkbase://blob/"] {
                    let mut rest = node.body.as_str();
                    while let Some(pos) = rest.find(needle) {
                        let tail = &rest[pos + needle.len()..];
                        let digits: String = tail
                            .chars()
                            .take_while(|c| c.is_ascii_digit())
                            .collect();
                        if let Ok(id) = digits.parse::<u64>() {
                            used.insert(id);
                        }
                        if digits.is_empty() {
                            rest = tail;
                        } else {
                            rest = &tail[digits.len()..];
                        }
                    }
                }
            }
            for id in self.blob_ids() {
                if !used.contains(&id) {
                    orphans_bytes += self.blob_meta(id).map(|m| m.size).unwrap_or(0);
                    self.remove_blob(id)?;
                    orphans_removed += 1;
                }
            }
        }

        // 真空压缩：把删除后残留的页真正还给文件系统
        self.db
            .compact()
            .map_err(|e| format!("压缩失败：{}", e))?;

        let after = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        Ok(TidyReport {
            before,
            after,
            trash_removed,
            orphans_removed,
            orphans_bytes,
        })
    }

    // ---------- 加密 ----------

    /// 设置密码（Some）或取消加密（None）。
    /// 因为明文↔密文的存储格式不同，这一步需要整库重写；
    /// 全部写操作在同一个事务里完成，中途断电不会留下半加密的库。
    pub fn set_password(&mut self, new_password: Option<&str>) -> Result<()> {
        match new_password {
            Some(pw) => {
                if pw.is_empty() {
                    return Err("密码不能为空".into());
                }
                let (vault, wrapped) = Vault::create(pw)?;
                let check = vault.check_blob()?;
                let kdf_json = serde_json::to_vec(&vault.params).map_err(err)?;
                self.rewrite_all(Some(&vault), Some((kdf_json, wrapped, check)))?;
                // 重写后旧版明文仍留在 redb 的 MVCC 旧页里，必须真空压缩才能真正抹掉
                self.db
                    .compact()
                    .map_err(|e| format!("加密后清理残留明文失败：{}", e))?;
                self.vault = Some(vault);
            }
            None => {
                self.rewrite_all(None, None)?;
                self.db
                    .compact()
                    .map_err(|e| format!("解密后整理失败：{}", e))?;
                self.vault = None;
            }
        }
        Ok(())
    }

    /// 校验当前密码是否正确（不修改任何数据）
    pub fn verify_password(&self, password: &str) -> bool {
        let Some(v) = &self.vault else { return false };
        let rtxn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let table = match rtxn.open_table(META) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let wrapped = match table.get("dek") {
            Ok(Some(v)) => v.value().to_vec(),
            _ => return false,
        };
        Vault::unlock(password, &v.params.clone(), &wrapped).is_ok()
    }

    /// 改密码：只重新包裹数据密钥，不重写正文与附件（瞬间完成）
    pub fn change_password(&mut self, old: &str, new: &str) -> Result<()> {
        if new.is_empty() {
            return Err("新密码不能为空".into());
        }
        let params = self
            .vault
            .as_ref()
            .map(|v| v.params.clone())
            .ok_or("这个库还没有设置密码")?;
        let wrapped = {
            let rtxn = self.db.begin_read().map_err(err)?;
            let table = rtxn.open_table(META).map_err(err)?;
            table
                .get("dek")
                .map_err(err)?
                .map(|v| v.value().to_vec())
                .ok_or("密钥数据缺失，无法修改密码")?
        };
        let mut vault = Vault::unlock(old, &params, &wrapped)?;
        let (new_params, new_wrapped) = vault.rewrap(new)?;
        let check = vault.check_blob()?;
        let kdf_json = serde_json::to_vec(&new_params).map_err(err)?;

        let wtxn = self.db.begin_write().map_err(err)?;
        {
            let mut table = wtxn.open_table(META).map_err(err)?;
            table
                .insert("kdf", kdf_json.as_slice())
                .map_err(err)?;
            table
                .insert("dek", new_wrapped.as_slice())
                .map_err(err)?;
            table.insert("check", check.as_slice()).map_err(err)?;
        }
        wtxn.commit().map_err(err)?;

        vault.params = new_params;
        self.vault = Some(vault);
        Ok(())
    }

    /// 用目标密钥重写全部数据。target=None 表示解密成明文库。
    /// new_meta=Some((kdf_json, wrapped_dek, check)) 表示顺带写入新密钥元数据。
    fn rewrite_all(
        &mut self,
        target: Option<&Vault>,
        new_meta: Option<(Vec<u8>, Vec<u8>, Vec<u8>)>,
    ) -> Result<()> {
        // 1) 用旧密钥把附件读成明文
        let mut blobs: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut metas: Vec<(u64, Vec<u8>)> = Vec::new();
        {
            let rtxn = self.db.begin_read().map_err(err)?;
            if let Ok(table) = rtxn.open_table(BLOBS) {
                for item in table.iter().map_err(err)? {
                    let (k, v) = item.map_err(err)?;
                    blobs.push((k.value(), self.dec(v.value())?));
                }
            }
            if let Ok(table) = rtxn.open_table(BLOB_META) {
                for item in table.iter().map_err(err)? {
                    let (k, v) = item.map_err(err)?;
                    metas.push((k.value(), self.dec(v.value())?));
                }
            }
        }

        // 2) 单个事务写回
        let wtxn = self.db.begin_write().map_err(err)?;
        {
            {
                let mut table = wtxn.open_table(NODES).map_err(err)?;
                for node in self.nodes.values() {
                    let json = serde_json::to_vec(node).map_err(err)?;
                    let enc = seal_opt(target, &json)?;
                    table.insert(node.id, enc.as_slice()).map_err(err)?;
                }
            }
            {
                let mut table = wtxn.open_table(BLOBS).map_err(err)?;
                for (id, plain) in &blobs {
                    let enc = seal_opt(target, plain)?;
                    table.insert(*id, enc.as_slice()).map_err(err)?;
                }
            }
            {
                let mut table = wtxn.open_table(BLOB_META).map_err(err)?;
                for (id, plain) in &metas {
                    let enc = seal_opt(target, plain)?;
                    table.insert(*id, enc.as_slice()).map_err(err)?;
                }
            }
            {
                let mut table = wtxn.open_table(META).map_err(err)?;
                let title = serde_json::to_vec(&self.title).map_err(err)?;
                table
                    .insert("title", seal_opt(target, &title)?.as_slice())
                    .map_err(err)?;
                let counter = serde_json::to_vec(&self.next_id).map_err(err)?;
                table
                    .insert("next_id", seal_opt(target, &counter)?.as_slice())
                    .map_err(err)?;
                match &new_meta {
                    Some((kdf, dek, check)) => {
                        table.insert("kdf", kdf.as_slice()).map_err(err)?;
                        table.insert("dek", dek.as_slice()).map_err(err)?;
                        table.insert("check", check.as_slice()).map_err(err)?;
                    }
                    None => {
                        table.remove("kdf").map_err(err)?;
                        table.remove("dek").map_err(err)?;
                        table.remove("check").map_err(err)?;
                    }
                }
            }
        }
        wtxn.commit().map_err(err)?;
        Ok(())
    }
}

/// 库统计
pub struct Stats {
    pub notes: usize,
    pub folders: usize,
    pub trash: usize,
    pub blobs: usize,
    pub blob_bytes: u64,
    pub file_bytes: u64,
    pub encrypted: bool,
}

/// 整理结果
pub struct TidyReport {
    pub before: u64,
    pub after: u64,
    pub trash_removed: usize,
    pub orphans_removed: usize,
    pub orphans_bytes: u64,
}

impl TidyReport {
    pub fn saved(&self) -> u64 {
        self.before.saturating_sub(self.after)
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

    // ---- 标签 ----
    lib.set_tags(note, vec!["重要".into(), " 项目 ".into(), "重要".into()])?;
    if lib.nodes.get(&note).map(|n| n.tags.len()).unwrap_or(0) != 2 {
        return Err("标签去重/去空白异常".into());
    }
    let all_tags = lib.all_tags();
    if !all_tags.iter().any(|(t, c)| t == "重要" && *c == 1) {
        return Err("全库标签统计异常".into());
    }
    if lib.search_tagged("麒麟", Some("重要")).len() != 1 {
        return Err("按标签过滤搜索异常".into());
    }
    if lib.search_tagged("麒麟", Some("无关")).len() != 0 {
        return Err("按标签过滤没排除不匹配的".into());
    }

    // ---- 内嵌图片链接 ----
    let img_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let img_id = lib.add_blob("pic.png", &img_bytes)?;
    lib.save_body(
        note,
        &format!("正文开头（含关键词 麒麟）\n\n![](blob:{})\n\n正文结尾", img_id),
    )?;
    let body = lib.nodes.get(&note).map(|n| n.body.clone()).unwrap_or_default();
    if !body.contains(&format!("![](blob:{})", img_id)) {
        return Err("图片链接没写进正文".into());
    }
    if lib.blob_bytes(img_id).as_deref() != Some(&img_bytes[..]) {
        return Err("图片字节读取异常".into());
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

    // ---- 压缩整理 ----
    let mut lib2 = Library::open(&lib_path)?;
    let junk = lib2.create_node(None, Kind::Note, "待清理")?;
    lib2.save_body(junk, "临时内容")?;
    lib2.trash(junk)?;
    let orphan = lib2.add_blob("orphan.bin", &[7u8; 4096])?;
    let rep = lib2.tidy(true, true)?;
    if rep.trash_removed != 1 {
        return Err(format!("整理时清空回收站异常：{}", rep.trash_removed));
    }
    if rep.orphans_removed != 1 {
        return Err(format!("整理时清理无主附件异常：{}", rep.orphans_removed));
    }
    if lib2.blob_bytes(orphan).is_some() {
        return Err("无主附件没被真正删除".into());
    }
    if lib2.count_notes() != 1 {
        return Err("整理后笔记数异常".into());
    }

    // ---- 加密 ----
    lib2.set_password(Some("测试密码123"))?;
    if !lib2.is_encrypted() {
        return Err("加密标记未生效".into());
    }
    drop(lib2);

    let raw = std::fs::read(&lib_path).map_err(err)?;
    if raw.windows(6).any(|w| w == "麒麟".as_bytes()) {
        return Err("加密后库文件里仍能搜到明文正文".into());
    }

    if !Library::probe(&lib_path)?.encrypted {
        return Err("探测不到加密标记".into());
    }
    match Library::open(&lib_path) {
        Err(e) if e == NEED_PASSWORD => {}
        Err(e) => return Err(format!("加密库未正确要求密码：{}", e)),
        Ok(_) => return Err("加密库竟然直接打开了".into()),
    }
    if Library::open_with_password(&lib_path, Some("错误密码")).is_ok() {
        return Err("错误密码竟然能打开加密库".into());
    }

    let mut lib3 = Library::open_with_password(&lib_path, Some("测试密码123"))?;
    if lib3.search("麒麟").len() != 1 {
        return Err("解密后正文搜索异常".into());
    }
    let att = lib3
        .nodes
        .values()
        .flat_map(|n| n.attachments.iter().copied())
        .next()
        .ok_or("解密后找不到附件")?;
    if lib3.blob_bytes(att).as_deref() != Some(&b"hello attachment"[..]) {
        return Err("解密后附件内容异常".into());
    }

    // ---- 改密码（只换包裹密钥，不动数据）----
    lib3.change_password("测试密码123", "新密码456")?;
    drop(lib3);
    if Library::open_with_password(&lib_path, Some("测试密码123")).is_ok() {
        return Err("改密码后旧密码仍然有效".into());
    }
    let mut lib4 = Library::open_with_password(&lib_path, Some("新密码456"))?;
    if lib4.search("麒麟").len() != 1 {
        return Err("改密码后数据异常".into());
    }

    // ---- 取消加密 ----
    lib4.set_password(None)?;
    drop(lib4);
    let lib5 = Library::open(&lib_path)?;
    if lib5.count_notes() != 1 || lib5.search("麒麟").len() != 1 {
        return Err("取消加密后数据不一致".into());
    }
    drop(lib5);

    // ---- MyBase 导出数据导入（OPML）----
    let mb_path = dir.join("mybase.opml");
    std::fs::write(
        &mb_path,
        "<?xml version=\"1.0\"?><opml><head><title>test</title></head><body>\
         <outline text=\"分类\" _note=\"说明\"><outline text=\"子笔记\" \
         _note=\"来自 MyBase 的正文\"/></outline></body></opml>",
    )
    .map_err(err)?;
    let (_, roots, _) = crate::mybase::parse(&mb_path)?;
    let mb_lib_path = dir.join("mybase.inkbase");
    let mut mb_lib = Library::open(&mb_lib_path)?;
    let counts = mb_lib.import_tree(&roots, None)?;
    if counts.0 != 0 || counts.1 != 2 {
        return Err(format!("MyBase 导入节点数异常：{:?}", counts));
    }
    if mb_lib.search("来自 MyBase").len() != 1 {
        return Err("MyBase 导入后正文搜索异常".into());
    }
    drop(mb_lib);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(format!(
        "自检通过：节点树 / 正文 / 搜索 / 标签 / 附件 / 导出 / 回收站 / 持久化 / 压缩整理 / 加密·改密·解密 / MyBase导入 均正常（库文件 {} 字节）",
        size
    ))
}
