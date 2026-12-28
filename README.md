# CrOCR · 本地离线 OCR

基于 **Tauri 2 + Rust** 与 **RapidOCR 算法（PP-OCRv4 ONNX 模型）** 的桌面 OCR 工具。所有推理都在本机完成，不联网、不上传任何文件。

## 功能

- **图片 OCR**：png / jpg / webp / bmp / tif / gif，单张或整批
- **PDF OCR**：pdfium 逐页渲染后识别，支持页码范围；可切换为直接提取文本层（电子版 PDF 更快）
- **OFD OCR**：解析 GB/T 33190 版式文档，优先取 `TextCode` 文本对象；扫描件自动回退到包内图片的 OCR
- **电子书 / 其他文档**：EPUB、MOBI/AZW3、FB2、CBZ（漫画包）、XPS/OXPS、PS/EPS
- **条码 / 二维码**：QR、Aztec、DataMatrix、PDF417、Code39/93/128、Codabar、ITF、EAN-8/13、UPC-A/E、DataBar；可关闭
- **鼠标截屏 OCR**：拖拽框选任意区域，`Alt+Shift+A`
- **按键截屏 OCR**：全局快捷键整屏识别，`Alt+Shift+Q`（快捷键可改）
- **视频逐帧 OCR**：ffmpeg 流式抽帧 + 差值哈希（dHash）去近似帧，只识别画面变化的帧
- **批量**：拖入文件或整个文件夹，任务队列顺序执行，可取消、可导出
- **排版对比**：每个页/帧可单独切换「按原图排版」，也可用「全排」一键全部开启
- **查找**：🔍 悬浮查找框，支持当前任务跨页/跨帧查找（Enter / Shift+Enter 跳转、命中高亮），勾选「全部分批」可跨所有任务结果检索
- **并发队列**：并发任务数可设 1-4 或「自动」（每 4 个逻辑核心 1 个队列，8 核→2、12 核→3、24 核→4），每个工作线程持有独立会话，单会话线程数 = 核心数 / 并发数
- **GPU 加速**：可选 DirectML 推理（`自动` 时高精度模型自动启用）。实测 1100×1430 页面：服务器版 CPU 35.8s → GPU 2.2s，轻量版 CPU 1.0s（GPU 反而略慢，故默认自动）。**检测阶段固定走 CPU**，识别与方向分类才用 GPU——DirectML 的数值差异会让临界的小字框随机消失，而检测本身很轻（一张 1280 长边的页面约 0.2-0.4 s）
- **小字补救**：低于识别阈值的框会自动外扩边缘重裁、二次识别并取较高分，表格里的姓名/单字单元格不再被静默丢弃
- **排障开关**：设置 → 排障 可显示结果面板的「诊断」「日志」按钮。诊断复制当前页全部识别行的文本、置信度与四角坐标（含检测框数与被阈值丢弃的候选行），日志复制最近运行记录（`[det]` / `[rec]` 明细）
- **截屏前隐藏本程序**：框选与全屏识别可分别设置是否先隐藏主窗口（截图里不会出现自己），识别完成或取消后自动恢复
- **主题**：暗色 / 亮色 / 跟随系统，右上角一键切换
- **启动不卡顿**：环境探测（ffmpeg / Ghostscript / 下载后端）在后台线程完成，窗口先出、状态灯先显示「检测中」再转绿
- **模型可选**：内置 PP-OCRv4 轻量版；可一键下载 PP-OCRv4 服务器版（约 200 MB，支持断点续传），或指定自定义模型目录

## 技术实现

| 环节 | 实现 |
| --- | --- |
| 检测 | PP-OCRv4 DB 检测模型，DB 后处理（二值化 → 膨胀 → 连通域 → 最小外接矩形 → 评分 → unclip 外扩）用 Rust 复刻 |
| 方向分类 | PP-OCR mobile cls，判定 180° 倒置并纠正 |
| 识别 | PP-OCRv4 rec + CTC 贪心解码，字符表直接读取 ONNX 模型 `character` 元数据；低分框外扩重裁 + 二次识别取较高分 |
| 推理 | ONNX Runtime（`ort` crate，动态加载 `onnxruntime.dll`） |
| 透视裁剪 | 自实现单应矩阵求解 + 双线性采样 |
| PDF | `pdfium-render`（动态加载 `pdfium.dll`） |
| 截屏 | `xcap` 抓取鼠标所在显示器，前端全屏遮罩拖拽选区 |
| 视频 | ffmpeg 管道输出 `rgb24` rawvideo，逐帧解析，无需落盘 |
| 电子书 | EPUB/CBZ/XPS 走 zip + XML：EPUB 抽 xhtml 文本、XPS 取 `Glyphs UnicodeString`、CBZ 逐图 OCR；MOBI 自行实现 PalmDOC 解压；FB2 直接解析 XML |
| PS/EPS | 调用本机 Ghostscript 渲染成 PNG 后 OCR（未安装则给出提示） |
| 条码 | `rxing`（ZXing 的 Rust 移植）多码扫描，结果与文本一起展示/导出 |

模型档案（`资源目录/models/<profile>/`，每个目录含 `det.onnx`、`rec.onnx`，可选 `cls.onnx`）：

| 档案 | 体积 | 特点 |
| --- | --- | --- |
| `mobile`（内置） | 约 16 MB | 速度快，样例图约 0.4 s，适合截屏与批量 |
| `server`（可选下载） | 约 200 MB | 更准（空格、易混字符明显更好），样例图约 4.8 s |
| 自定义目录 | 任意 | 自行放入同结构 ONNX 模型 |

服务器版模型可在「设置 → 识别模型」里点击下载（写入用户数据目录，支持断点续传），也可离线获取：`npm run assets:server`。

性能参考（1100×1430 中文页面，release 构建，RTX 级独显 + i7）：

| 模型 | CPU | DirectML GPU |
| --- | --- | --- |
| PP-OCRv4 轻量版 | 1.0 s | 3.1 s（小模型 GPU 有调度开销） |
| PP-OCRv4 服务器版 | 35.8 s | 2.2 s |

实测批量（180 张 1100×1430 中文截图，服务器版 + DirectML）：**约 1.2 s/张**，全程 CPU 则约 30 s/张——这也是「批量很慢」的常见原因：高精度模型默认是 FP32 大模型。

参数默认值：`det_limit_side_len=1280`（max 模式，长边超限才缩小）、`det_box_thresh=0.5`、`det_unclip_ratio=1.6`、`max_side_len=2000`、`text_score=0.5`、`rec_img_shape=3×48×320`，可在设置面板中调整。检测阈值/边长调高更不容易丢小字，代价是耗时增加；`text_score` 调低会放入更多低置信度结果。多尺度补检（放大 1.5× 再检一遍）默认关闭，可在 `OcrConfig.multi_scale_det` 打开。

## 开发环境

- Node.js 18+
- Rust 1.77+（MSVC 工具链）
- WebView2 运行时（Win10/11 自带）
- 可选：`ffmpeg`（视频识别需要）

```bash
npm install
npm run assets     # 下载 OCR 模型、pdfium.dll、onnxruntime.dll 到 src-tauri/resources
npm run app:dev    # 开发模式（热更新）
npm run app:build  # 打包 NSIS 安装程序，产物在 src-tauri/target/release/bundle/nsis/
npx tauri build --no-bundle   # 只出可执行文件（不打包安装器），产物 target/release/cr-ocr.exe
```

> 首次 `cargo` 构建会下载并编译约 500 个 crate（10-20 分钟），之后增量构建约 1-3 分钟。
> `npm run app:build` 首次会下载 NSIS 打包工具（GitHub）；若下载被墙，可手动下载 [nsis-3.13.zip](https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip) 解压后设置 `NSIS_PATH` 指向含 `makensis.exe` 的目录再执行打包，或改用 `npx tauri build --no-bundle` 只出可执行文件。

> `src-tauri/resources` 下的模型与 DLL 体积较大，未纳入版本库，用 `npm run assets` 获取（默认走 hf-mirror 镜像）。
> 若网络受限，可手动把 `ch_PP-OCRv4_det_infer.onnx`、`ch_PP-OCRv4_rec_infer.onnx`、`ch_ppocr_mobile_v2.0_cls_infer.onnx` 放到 `src-tauri/resources/models/`，把 `pdfium.dll`、`onnxruntime.dll` 放到 `src-tauri/resources/`。

## 目录结构

```
src/                     React 前端（任务队列 / 结果面板 / 截屏遮罩 / 设置）
src-tauri/src/
  ocr/                   RapidOCR 的 Rust 实现
    engine.rs            检测→裁剪→方向分类→识别的完整流水线
    db.rs                DB 后处理
    geometry.rs          凸包 / 最小外接矩形 / 多边形外扩 / 评分
    imageops.rs          缩放、归一化、透视裁剪、dHash
    ctc.rs               CTC 解码 + ONNX 元数据解析
  formats/               image / pdf / ofd / video / screen 适配层
  jobs.rs                任务队列、后台工作线程、导出
  lib.rs                 Tauri 命令与窗口/快捷键
```

## 说明与限制

- OFD 走「文本对象提取 + 内嵌图片 OCR」路线，不做完整版式渲染（OFD 渲染器不在本项目范围内）；纯矢量扫描件若既无文本对象也无内嵌图片，会提示无法识别。
- 下载：模型 / ffmpeg / Ghostscript 都支持一键下载。下载前会**并发测速**所有候选源（含 ghfast、gh-proxy、ghproxy.net、ghp.ci 等 GitHub 镜像，256 KB 取样、8 秒封顶），按实测速度排序后取最快的开始，失败或掉速（<4 KB/s 持续 30 秒）自动换下一个源并续传。系统没有 `curl.exe` 时自动退回 Windows 自带 PowerShell 的 `Invoke-WebRequest`（整包重下）托底。
- 视频识别依赖 `ffmpeg`/`ffprobe`；PS/EPS 依赖 Ghostscript。两者都可以在「设置」里一键下载（断点续传，GitHub 源自动走 ghfast/gh-proxy 等镜像），也支持手动指定 exe 路径；视频默认按 1 帧/秒抽帧，可调。
- PS/EPS 需要本机安装 Ghostscript（「一键下载」会下载官方安装包并请求 UAC 提权静默安装到数据目录；若 UAC 被拒绝，可手动安装后在设置里指定 `gswin64c.exe`）；MOBI 若为 HUFF/CDIC 压缩会提示先用 Calibre 转 EPUB（PalmDOC 与未压缩版本可直接读）。
- 条码识别基于 ZXing 的 Rust 移植：Micro QR、MaxiCode 暂无解码实现（ZXing 本身也不支持读取）。
- 任务按队列顺序处理并实时回报进度；并发任务数可设 1-4 或「自动」（按逻辑核心数分配，每 4 核 1 个队列），每个队列持有独立推理会话。
- 也支持把文件（或文件夹）作为命令行参数启动，例如 `CrOCR.exe D:\扫描件\`，会自动入队并开始识别，可用于文件关联。
- 若快捷键被其他软件占用，启动时会给出提示，可在设置里改成其他组合。

## 验证

```bash
cd src-tauri
cargo test                 # 单元测试 + 图片/PDF/OFD/截屏 端到端测试
cargo test --test ocr_smoke -- --nocapture   # 查看逐行识别结果
```

`tests/assets/sample.png|pdf|ofd` 为测试样例：图片与 PDF 走完整 OCR，OFD 走文本对象提取。


## 关于

- 作者：CrazYan · cnzyan@qq.com
- 版本：0.6.10（程序内「设置 → 关于」可查看，顶栏也显示）
- 许可证：**MITNC-1.1（MIT + No Capture）**，SPDX `LicenseRef-MITNC-1.1`。这是源码可见许可证，**不是 OSI 开源许可**：在 MIT 授权之上，明确保留文本与数据挖掘权，禁止「Excluded Party」（对公开模型设置非对称研究限制，或以邀请制/审核制独占方式对外提供前沿能力的一方）及其受控集团、代理与托管中间商抓取、摄取、训练、微调、蒸馏、评测或使用本作品及其衍生数据集；MIT 其余条款与免责声明不变。完整条款见 [LICENSE](LICENSE)。

### 隐私

所有识别均在本机完成，不上传图片/文档/视频/截图/识别结果，无统计埋点、无账号体系。联网行为只有三类且都由用户主动触发：下载高精度模型、一键下载 ffmpeg/Ghostscript、点击邮箱地址；下载前会对候选源（hf-mirror 与 ghfast/gh-proxy/ghproxy.net 等公共 GitHub 镜像）做约 256 KB 的小样本测速再连最快源，镜像只能看到请求的文件地址，看不到识别内容。配置、模型与组件保存在用户数据目录（`%APPDATA%\com.crocr.app` 下的 `models/`、`components/`），删除即清除；程序不安装后台服务、不留驻进程。剪贴板只在点击「复制」时写入；只有在主动触发框选/全屏截屏时才截屏。Ghostscript 一键安装会请求 UAC 管理员权限，由系统与官方安装器完成。

开源引用：Tauri 2（MIT/Apache-2.0）、ONNX Runtime（MIT）、RapidOCR PP-OCRv4 模型（Apache-2.0）、pdfium（BSD-3-Clause）、pdfium-render（MIT）、rxing/ZXing（Apache-2.0）、image/zip/quick-xml/xcap/serde 等（MIT/Apache-2.0）、NSIS（zlib/libpng）。Ghostscript（AGPL-3.0）与 FFmpeg（LGPL/GPL）**不随程序分发**，仅在你自行下载或安装后被调用，许可与合规义务由所用发行版决定。

### 未成年人保护

本软件为离线生产力工具，不含社交、支付、广告、内容推荐或账号体系，不收集任何个人信息（含未成年人信息）。未成年人应在监护人指导下使用，识别内容的来源合法性、版权与适当性由使用者及监护人负责。若监护人认为未成年人经邮件等方式提供了个人信息，可联系 cnzyan@qq.com 要求删除。
