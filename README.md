# RoayMusic

本地音乐播放器，面向 Windows x64。界面使用 React 19、TypeScript 5 和 Vite 6，桌面端使用 Tauri 2。应用不包含示例曲库。

## 构建

在具备 MSVC、Windows SDK、WebView2、Rust、Node.js 和 pnpm 的主机上运行以下 PowerShell 命令。首次安装需要可用的依赖源或已填充的缓存，包括 NSIS 打包工具。

```powershell
# 在项目根目录执行
pnpm install
pnpm tauri build
```

默认输出为 `src-tauri\target\release\roay-music.exe` 和 `src-tauri\target\release\bundle\nsis\` 下的安装程序。若主机继承了沙箱的 `CARGO_NET_OFFLINE=true` 且缺少依赖，需要在有网络的构建进程中解除该环境变量。提交首次成功构建产生的两个锁文件可固定后续构建版本。

## 无界面检查

```powershell
pnpm test
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo test --manifest-path src-tauri/Cargo.toml
```

`pnpm icons` 可以重新生成项目内的全部图标。音频测试使用临时生成的单声道 PCM 文件，无需访问扬声器。

## 使用

- 在「设置 → 音乐资料库」或空资料库中添加文件夹，或将文件、目录拖入窗口。双击歌曲播放，点击爱心收藏。右键菜单提供「播放」「下一首播放」「在文件夹中打开」「详细信息」。
- 在「详细信息」中可按当前筛选顺序浏览歌曲。文件属性、专辑封面和高级标签共用草稿。常用字段编辑首个值，其他同名项可在高级标签中逐项修改。频谱与体检页暂未开放。
- 保存时先写入同目录临时副本，校验音频属性、标签和图片后替换原件。封面优先使用内嵌图片，其次查找与歌曲同名或名为 cover、folder、front 的图片。更换正面封面会保留背面图片和外部文件。
- 「导入 .lrc」只更新内嵌文本草稿。「嵌入外部 .lrc 并删除外部文件」会检查同名音频，并在保存后重新打开音频、核对歌词和共用文件列表，再删除外部歌词。修改歌词草稿会取消删除。
- 播放队列取自开始播放时的列表。单曲循环仅在自然播放结束时重复。空格切换播放，Ctrl 加左右方向键切歌。
- 歌词优先读取同名 LRC，支持 UTF-8 和 GB18030，其次读取内嵌歌词。点击带时间戳的行跳转。滚动浏览后会恢复跟随。
- 开启「歌词景深模糊」后，可调整歌词视口顶部和底部各自的模糊范围（默认各 28%，可调 5% 至 45%）。中间区域保持清晰。
- 在「设置 → 音乐资料库」中取消勾选文件夹会隐藏歌曲、清理播放队列并跳过该目录的扫描。重新勾选即可恢复缓存歌曲和收藏。单独导入的子目录以自己的勾选状态为准。移除文件夹不会删除原始文件。
- 便携模式在可执行文件旁的 `data` 目录保存 `library.json`、`session.json` 和 `window.json`。封面缓存位于 `data\cache\covers`。如缓存被系统清理，重新扫描即可重建。
- 音频经 Symphonia 解码并以浮点采样送入 Rodio 混音器。Opus 使用 ruopus，支持单声道和立体声。输出使用默认系统设备，可能经过系统重采样。无索引音频的远距离定位可能较慢。

## 文件清单

```text
RoayMusic/
├── .gitignore                      构建和验证产物排除规则
├── README.md                       构建、使用与验证记录
├── index.html                      冷启动底色和网页入口
├── package.json                    前端依赖和命令
├── pnpm-workspace.yaml             esbuild 安装脚本许可
├── tsconfig.json                   严格类型检查
├── scripts/
│   ├── icons.mjs                   PNG 与多分辨率 ICO 生成器
│   ├── icons.test.mjs              图标格式与数据完整性检查
│   ├── model.test.mjs              歌词、队列与曲库回归测试
│   ├── store.test.mjs              文件夹状态、播放与持久化集成测试
│   └── trackDraft.test.mjs         标签草稿与重复键测试
├── src/
│   ├── main.tsx                    启动、窗口按钮、背景与设置
│   ├── Library.tsx                 虚拟列表、搜索、收藏与菜单
│   ├── TrackDetails.tsx            歌曲详情和编辑界面
│   ├── trackDraft.ts               共享草稿和标签差异
│   ├── Player.tsx                  播放控制、封面、音量与滚动歌词
│   ├── model.ts                    数据类型、曲库合并、歌词与队列逻辑
│   ├── store.ts                    持久化、事件、拖放与音频命令
│   ├── ui.tsx                      图标、模态框和弹簧动画
│   └── style.css                   响应式深浅色玻璃界面
└── src-tauri/
    ├── Cargo.toml                  Rust 依赖与功能选项
    ├── build.rs                    Tauri 构建入口
    ├── tauri.conf.json             窗口、静态资源、安全策略与 NSIS
    ├── capabilities/
    │   └── default.json            主窗口权限
    ├── icons/
    │   ├── 32x32.png               小图标
    │   ├── 128x128.png             标准图标
    │   ├── 128x128@2x.png          高分辨率图标
    │   ├── icon.png                512 像素图标
    │   └── icon.ico                Windows 多分辨率图标
    └── src/
        ├── main.rs                 单实例、托盘、系统窗口与文件夹选择
        ├── audio.rs                音频线程、播放状态与 Windows SMTC
        ├── decode.rs               分块解码、采样转换与定位
        ├── library.rs              扫描、元数据、歌词与音频集成测试
        ├── cover.rs                原图信息、封面缓存与颜色提取
        ├── details.rs              详情读取与事务保存
        ├── details/tests.rs        临时文件写回与安全检查
        ├── tags.rs                 原始标签读写和校验
        ├── storage.rs              JSON 读取与临时文件替换
        └── sylt.rs                 ID3 同步歌词解析
```

## 首次离线验证记录

以下结果来自生成项目时的沙箱。隔离验证目录仅用于检查，交付前已清理。

| 命令 | 结果 |
| --- | --- |
| `node scripts/icons.mjs` | 成功生成全部图标 |
| `node --experimental-strip-types --test --test-isolation=none scripts/*.test.mjs` | 5 项通过 |
| `cargo metadata --manifest-path src-tauri/Cargo.toml --no-deps --offline --format-version 1` | 成功读取清单 |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | 通过 |
| `cargo check --offline --manifest-path src-tauri/Cargo.toml` | 本地缺少 encoding_rs，无法解析完整依赖 |
| `pnpm test` | 默认存储数据库不可写，改用上方等价 Node 命令 |
| `pnpm install --offline --ignore-scripts --store-dir .\store` | 在隔离项目中从本地缓存安装可用的前端检查工具 |
| `node node_modules/typescript/bin/tsc --noEmit` | 隔离副本通过，TypeScript 5.9.2 |
| `node node_modules/vite/bin/vite.js build` | 隔离副本通过，缓存版本为 Vite 8.4.1 |
| `cargo test --offline --manifest-path .verify/native/Cargo.toml` | 隔离副本通过封面与 SYLT 两项测试 |
| `cargo check --offline --manifest-path .verify/native/Cargo.toml --features custom-protocol` | 隔离副本通过窗口、托盘、对话框、存储和前端资源嵌入检查 |

隔离 Rust 项目仅使用已有缓存，移除了音频、扫描模块和资源协议功能，并通过本地路径解析缓存中的 pin-project-lite。正式项目保留完整功能且不引用隔离目录。完整 Vite 6 与 Rust 编译、WAV 集成测试、NSIS 打包、音频设备、窗口动效以及托盘和媒体按键仍需在主机上验证。
