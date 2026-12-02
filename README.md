# InkBase — 本地树形知识库（MyBase 风格）

纯 Rust 编写的**原生桌面**知识管理软件，参考 [MyBase](https://www.wjjsoft.com/mybase_desktop_cn.html) 的信息组织方式：
左侧无限层级目录树，右侧编辑区，全部内容存在**一个文件**里，拷走即备份。

目标平台：**Linux ARM64（银河麒麟 V10 / 统信 UOS / 飞腾 / 鲲鹏）**，同时兼容 x86_64 Linux。
不依赖浏览器内核、不依赖 GTK/WebKit，单个可执行文件即可运行。

![界面预览](docs/screenshot-light.png)

---

## 一、已实现的功能

| 能力 | 说明 |
| --- | --- |
| 目录树 | 无限层级文件夹 / 笔记，右键菜单新建、重命名、标星、上移下移、降级、提升 |
| 编辑器 | Markdown 源码编辑 + 实时预览，编辑 / 分栏 / 预览三种布局；格式工具栏一键插入标题、列表、表格、引用、代码块 |
| 排版渲染 | 标题、粗体、斜体、行内代码、删除线、高亮、引用、有序/无序列表、代码块、表格、分割线、**内嵌图片** |
| 全文搜索 | 标题 + 正文实时检索，结果带上下文片段，点击直达；可按标签过滤 |
| 标签体系 | 给笔记打标签（标题下方输入回车添加，点标签删除）；左侧按标签一键筛选；时间线里也显示标签 |
| 时间线视图 | 左侧「大纲 / 时间线」切换；时间线按更新时间倒序列出笔记，点击直达 |
| 附件 | 任意文件拖进窗口或按钮添加，内嵌进库文件，可打开 / 另存 / 插入正文链接 / 移除 |
| 内嵌图片 | 正文 `![](blob:N)` 直接显示成真实图片；Word / MyBase 导入的图片自动转成这种链接，压缩整理时不会被误删 |
| 回收站 | 删除先进回收站，可恢复或彻底删除（防误删） |
| 自动保存 | 停止输入 0.6 秒自动落盘，切换笔记、退出前强制保存 |
| 导入 Word | 直接导入 `.docx`：标题层级、粗体/斜体/删除线、有序/无序列表、表格、图片全部转成 Markdown，图片自动存为该笔记的附件并内嵌显示 |
| 导入 MyBase 导出数据 | 支持 **OPML 文档 / HTML 文件 / HTML 磁盘目录树**（`文件 → 导入 MyBase 导出数据…`）：节点树、正文、表格、图片一起导入，图片转成内嵌附件 |
| 导入导出 | 导入单个 Markdown；整库导出为 Markdown 目录（保留树结构 + `_attachments`） |
| 单文件存储 | `.inkbase` 一个文件包含全部笔记与附件，事务写入，断电不易损坏 |
| 库维护 / 压缩整理 | 查看库统计；一键清空回收站、清理无主附件，并真空压缩数据库文件把空间还给系统 |
| 加密库 | 可选密码保护：标题、正文、附件全部认证加密；改密码只换包裹密钥，瞬间完成；打开时弹窗解锁 |
| 界面 | 深浅色切换、整体缩放（A-/A+）、中文字体自动探测（Noto CJK / 文泉驿 / 麒麟自带字体） |
| 应用图标 | L 与 K 组合：L 的竖线与 K 的主干重合，K 的分叉化作知识树；Windows 内嵌 exe 图标，Linux 安装脚本注册到开始菜单 |
| 内置自检 | `--selftest` 一条命令验证存储、搜索、附件、导出、回收站、压缩整理、加密全链路 |

### 与 MyBase 的差距（仍未做）

- **富文本所见即所得**：现在是 Markdown 源 + 实时预览（有格式工具栏辅助），不是 Word 式直接排版。egui 没有成熟的 WYSIWYG 编辑器，真要做到需要在文本渲染层重做一套光标/选区/富文本模型，代价极高，暂不做。
- **日历视图**：已有时间线（按更新时间倒序），日历月视图暂未做。
- **多库同时打开**：当前一次打开一个库。
- **直接读取 `.nyf` 源文件**：`.nyf` 是 MyBase 私有二进制容器（新版带 AES-256），没有公开格式规范，硬解析风险高且随时可能随 MyBase 升级失效。可通过 MyBase 自带的「导出 OPML / 导出磁盘目录树」完整迁入，正文、树结构和图片都能带过来。

其余差距（标签、图片内嵌、表格插入、时间线、MyBase 导出导入）已在 v0.4.0 补齐。

---

## 二、在银河麒麟 ARM 上编译（推荐）

把整个 `inkbase/` 目录拷到麒麟机器上，然后：

```bash
cd inkbase
bash build-kylin.sh
```

脚本会自动装依赖（`build-essential`、X11/Wayland/GL 头文件、中文字体）、
没有 Rust 就装 Rust（走中科大镜像）、然后 `cargo build --release`。

编译完成后直接运行：

```bash
./target/release/inkbase
```

### 手动编译（如果想自己控制）

```bash
# 麒麟 V10 基于 Debian/Ubuntu，用 apt
sudo apt install -y build-essential pkg-config curl \
    libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
    libgl1-mesa-dev fonts-noto-cjk

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
source $HOME/.cargo/env
cargo build --release
```

> 首次编译需要下载约 250 个 crate，3~10 分钟。若网络慢，先配置 crates 镜像（见 `build-kylin.sh` 里的注释）。

### 安装到开始菜单

```bash
bash packaging/install.sh     # 拷到 /opt/inkbase 并注册 .desktop
```

---

## 三、用 GitHub Actions 云端编出 ARM64 版（不用装任何环境）

**已经编好了，直接下**：<https://github.com/pxret/inkbase/releases/tag/v0.2.0>

```bash
wget https://github.com/pxret/inkbase/releases/download/v0.2.0/inkbase-linux-arm64
chmod +x inkbase-linux-arm64 && ./inkbase-linux-arm64 --demo
```

仓库里也带好了 `.github/workflows/build-linux.yml`，推到 GitHub 后自动编出两个产物：

| 产物 | 适用机器 |
| --- | --- |
| `inkbase-linux-arm64` | 银河麒麟 V10 / 飞腾 / 鲲鹏（ARM64） |
| `inkbase-linux-x64` | 普通 x86_64 Linux |

**为什么用 Debian 11 容器编译**：麒麟 V10 的 glibc 是 2.31。若在 ubuntu-22.04 上直接编，
产物会要求 glibc 2.35，拷到麒麟上会报 `GLIBC_2.34 not found` 起不来。
工作流固定用 `debian:bullseye`（glibc 2.31），并把产物实际依赖的最高 glibc 版本写进
`glibc-required.txt` 一起打包，方便以后排查兼容性。

### 操作步骤

1. 在 GitHub 建一个**空仓库**（不要勾 README / .gitignore），名字随意，例如 `inkbase`。
2. 在 `inkbase/` 目录执行：

```bash
git init -b main
git add .
git commit -m "InkBase: 原生 Rust 树形知识库"
git remote add origin https://github.com/<你的用户名>/inkbase.git
git push -u origin main
```

3. 打开仓库页面 → **Actions** 标签 → 左侧 `Build Linux` → 等 5~10 分钟跑完变绿。
4. 点进这次运行 → 页面最下方 **Artifacts** → 下载 `inkbase-linux-arm64.zip`。
5. 拷到麒麟机器上：

```bash
unzip inkbase-linux-arm64.zip
chmod +x inkbase
./inkbase --demo
```

### 打 tag 自动发 Release

```bash
git tag v0.1.0
git push origin v0.1.0
```

之后在仓库的 **Releases** 页面就能直接看到可下载的 `inkbase` 二进制。

> 如果 Actions 报错，把失败的日志（红色那一步）发我，我按报错改工作流。
> 最常见的是某个图形库缺 arm64 版本，往 `.github/workflows/build-linux.yml`
> 的 `apt-get install` 里加对应 `:arm64` 包即可。

---

## 四、在 x86 电脑上交叉编译 ARM 版

如果你手上只有 x86 的 Linux（或 CI），可以一次编出 ARM64 二进制再拷到麒麟：

```bash
bash cross-build-arm64.sh
# 产物：target/aarch64-unknown-linux-gnu/release/inkbase
```

拷到麒麟上 `chmod +x inkbase && ./inkbase` 即可。目标机只需要有 OpenGL 和 X11/Wayland。

---

### 在 Windows 上试用（可选，只是为了先看效果）

`dist/inkbase-windows-x64.exe` 是**同一份代码**编出来的 Windows 单文件版，静态链接（不依赖 libgcc/运行库），
双击即可，或命令行 `inkbase-windows-x64.exe --demo` 打开演示库。它证明了这是原生桌面程序，不是网页套壳；
正式使用还是建议在麒麟机器上编译。

自己重编（需要 Rust + MinGW-w64）：

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo +stable-x86_64-pc-windows-gnu build --release
```

---

## 五、使用说明

### 两个命令行参数

```bash
./inkbase --demo       # 直接创建并打开一个演示库，第一次试用推荐
./inkbase --selftest   # 不启动界面，跑一遍数据层自检并打印结果
```

`--selftest` 会依次验证：建节点、写正文、全文搜索、**标签去重/筛选**、**内嵌图片链接与字节**、附件读写、整库导出、回收站恢复/彻底删除、重新打开后数据一致、压缩整理（内嵌图片不被误删）、加密/改密/解密、**MyBase OPML 导入**，并确认加密后库文件里搜不到明文。

### 导入 Word 文档

「文件 → 导入 Word (.docx)…」选择文件，或直接把 `.docx` 拖进窗口。导入后：

- 在**当前选中的文件夹**下新建一条笔记（选中笔记时建在它的同级）
- 标题取文档里第一个标题，没有则用文件名
- 正文转成 Markdown：标题层级、粗体/斜体/删除线、有序/无序列表、表格都会保留
- 文档里的图片抽出存为该笔记的附件，正文里变成 `![](blob:N)`，**预览里直接显示真实图片**
- 图片可在附件栏点「打开」看原图，或「另存为」导出

只支持 `.docx`（Word 2007 以后）。老的 `.doc` 是二进制格式，请先在 Word/WPS 里「另存为 .docx」。
想先看转换效果而不入库，可以用命令行：`inkbase --docx-test 文件.docx`，会把 Markdown 直接打印出来。

### 从 MyBase 迁移数据

「文件 → 导入 MyBase 导出数据…」可以选中以下三种之一：

| 在 MyBase 里先这样做 | 选择什么 | 导入效果 |
| --- | --- | --- |
| 分享 → 导出 OPML 文档 | 导出的 `.opml` / `.xml` 文件 | 按 outline 层级建文件夹/笔记树，正文保留 |
| 分享 → 导出磁盘目录树 | 导出的**文件夹** | 文件夹变文件夹，每个 `.html` 变笔记，正转 Markdown，目录里的图片转成内嵌附件 |
| 导出单个 HTML | 该 `.html` 文件 | 建一条笔记 |

说明：

- **不能直接读 `.nyf`**：那是 MyBase 私有二进制容器（新版还带 AES-256 加密），没有公开格式规范。上面的导出格式都是标准文本，迁移更可靠。
- 导入位置：当前选中的文件夹下；没选则在库根。
- 正文里的标题、粗体、列表、表格、图片都会尽量转换；个别 MyBase 专有样式会降级成纯文本。
- 想先看解析结果而不入库：`inkbase --mybase-test 文件.opml`（或目录），会打印识别出的节点大纲。

### 第一次启动

1. 菜单 `文件 → 新建知识库…`，选一个目录，输入文件名（如 `我的知识库.inkbase`）
2. `Ctrl+N` 新建笔记，`Ctrl+Shift+N` 新建文件夹
3. 右键任意节点可以建子项、改名、移动
4. 直接把文件拖进窗口 = 给当前笔记加附件

### 快捷键

| 快捷键 | 功能 |
| --- | --- |
| `Ctrl + N` | 新建笔记 |
| `Ctrl + Shift + N` | 新建文件夹 |
| `Ctrl + S` | 立即保存 |
| `Ctrl + F` | 搜索 |
| `F2` | 重命名当前项 |
| `Ctrl + B` / `Ctrl + I` | 加粗 / 斜体选中文字 |
| `Ctrl + 1 / 2 / 3` | 编辑 / 分栏 / 预览 |

### 压缩整理

菜单 `文件 → 库维护 / 压缩整理…`：

- 上方显示笔记数、文件夹数、回收站条数、附件数量与体积、库文件大小、是否已加密
- 勾选「清空回收站」可彻底删除回收站内容；勾选「清理无主附件」可删除不再被任何笔记引用的附件
- 点「立即整理」会真空压缩数据库，把删除后残留的空间真正还给文件系统，并显示整理前后大小

日常编辑不用频繁整理；发现库文件比内容大很多、或刚批量删除过内容时做一次即可。
整理过程由数据库事务保护，失败不会损坏库。

### 加密库

菜单 `文件 → 设置密码…` 给当前库加密码。开启后标题、正文、附件元数据和附件内容都以密文写入。

- 算法：Argon2id（32 MB / 3 轮）从密码派生 KEK，XChaCha20-Poly1305 认证加密；数据密钥 DEK 随机生成，用 KEK 包裹后存在库里
- **改密码**：`文件 → 修改密码…`，只重新包裹 DEK，正文和附件一个字节都不用重写，瞬间完成
- **取消加密**：`文件 → 取消加密…`，需验证当前密码；这一步会把全部数据重写成明文
- 打开加密库时会弹解锁框；密码错误会明确报错，不会把库损坏
- 首次加密 / 取消加密需要重写整库，之后自动做一次真空压缩，把 redb 旧页里残留的明文一并抹掉
- 忘记密码无法找回（没有后门），请务必单独记好

### 数据与备份

- 所有内容在 `.inkbase` 单文件里（redb 嵌入式数据库，事务写入）
- 备份 = 复制这个文件；迁移 = 拷到新机器打开；加密库拷走后仍需密码才能打开
- 最近打开的库记录在 `~/.config/inkbase/config.json`
- 额外保险：`文件 → 整库导出为 Markdown…` 生成纯文本副本，任何编辑器都能读
  （**注意：导出的 Markdown 是明文的**，加密库导出时请妥善保管）

---

## 六、技术选型

| 部分 | 选择 | 原因 |
| --- | --- | --- |
| GUI | `egui` / `eframe`（OpenGL 即时模式） | 纯 Rust、无 GTK/WebKit 依赖，交叉编译干净，ARM 上只要 OpenGL 2.1 |
| 存储 | `redb`（纯 Rust 嵌入式 KV） | 单文件、ACID 事务、无 C 依赖，交叉编译不需要 libsqlite |
| 文本 | 自写轻量 Markdown 渲染 | 不引第三方解析器，排版直接落到 egui，中文字距可控 |
| 加密 | `argon2` + `chacha20poly1305`（RustCrypto） | 纯 Rust 无 C 依赖，ARM64 交叉编译干净；两级密钥使改密码为 O(1) |
| 字体 | 运行时探测系统 CJK 字体 | 麒麟自带 Noto CJK / 文泉驿，无需打包几十 MB 字体 |

代码结构：

```
src/main.rs     入口、窗口参数
src/app.rs      界面与交互（目录树、编辑区、搜索、附件、回收站）
src/store.rs    数据层（节点树、附件、导入导出、全文检索、压缩整理、加密）
src/crypto.rs   加密层（Argon2id 派生、XChaCha20-Poly1305、两级密钥）
src/md.rs       Markdown → egui 排版（含内嵌图片渲染）
src/picker.rs   内置文件选择器（不依赖 portal/GTK）
src/docx.rs     Word (.docx) → Markdown 转换
src/mybase.rs   MyBase 导出（OPML / HTML / HTML 目录树）→ 中立节点树
```

约 5400 行，无 unsafe。

### 交付前的验证情况

- `cargo build --release` 通过，0 warning
- 实际启动运行并截图确认：目录树、Markdown 排版、深浅色主题、中文字体均正常
- `--selftest` 全链路通过：节点树 / 正文 / 搜索 / 标签 / 内嵌图片 / MyBase 导入 / 附件 / 导出 / 回收站 / 压缩整理 / 加密·改密·解密
- 自检会检查加密后的库文件里搜不到明文正文（redb 旧页已通过真空压缩抹除）
- `dist/inkbase-windows-x64.exe` 为 MinGW 静态链接单文件，无额外 DLL 依赖
- ARM64 版由 GitHub Actions 在 Debian bullseye 容器中交叉编译产出，glibc 要求 ≤ 2.30，
  可直接运行于银河麒麟 V10（详见第三节）

---

## 七、排错

**启动报 `failed to initialize any backend` / 白屏**
麒麟的显卡驱动可能没提供 GL 3.2。先试软件渲染：

```bash
LIBGL_ALWAYS_SOFTWARE=1 ./inkbase
```

**中文显示成方块**
装字体后重启程序：

```bash
sudo apt install fonts-noto-cjk   # 或 fonts-wqy-microhei
```

**Wayland 下窗口异常**
强制走 X11：

```bash
WAYLAND_DISPLAY= ./inkbase
```

**提示缺少 `libxkbcommon.so.0` 等**
```bash
sudo apt install libxkbcommon0 libxkbcommon-x11-0 libgl1 libegl1
```
