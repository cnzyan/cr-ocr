# CrOCR · 本地离线 OCR

基于 **Tauri 2 + Rust** 与 **RapidOCR 算法（PP-OCRv4 ONNX 模型）** 的桌面 OCR 工具。所有推理都在本机完成，不联网、不上传任何文件。

## 功能

- **图片 OCR**：png / jpg / webp / bmp / tif / gif，单张或整批
- **PDF OCR**：pdfium 逐页渲染后识别，支持页码范围；可切换为直接提取文本层（电子版 PDF 更快）
- **OFD OCR**：解析 GB/T 33190 版式文档，优先取 `TextCode` 文本对象；扫描件自动回退到包内图片的 OCR
- **鼠标截屏 OCR**：拖拽框选任意区域，`Alt+Shift+A`
- **按键截屏 OCR**：全局快捷键整屏识别，`Alt+Shift+Q`（快捷键可改）
- **视频逐帧 OCR**：ffmpeg 流式抽帧 + 差值哈希（dHash）去近似帧，只识别画面变化的帧
- **批量**：拖入文件或整个文件夹，任务队列顺序执行，可取消、可导出

## 技术实现

| 环节 | 实现 |
| --- | --- |
| 检测 | PP-OCRv4 DB 检测模型，DB 后处理（二值化 → 膨胀 → 连通域 → 最小外接矩形 → 评分 → unclip 外扩）用 Rust 复刻 |
| 方向分类 | PP-OCR mobile cls，判定 180° 倒置并纠正 |
| 识别 | PP-OCRv4 rec + CTC 贪心解码，字符表直接读取 ONNX 模型 `character` 元数据 |
| 推理 | ONNX Runtime（`ort` crate，动态加载 `onnxruntime.dll`） |
| 透视裁剪 | 自实现单应矩阵求解 + 双线性采样 |
| PDF | `pdfium-render`（动态加载 `pdfium.dll`） |
| 截屏 | `xcap` 抓取鼠标所在显示器，前端全屏遮罩拖拽选区 |
| 视频 | ffmpeg 管道输出 `rgb24` rawvideo，逐帧解析，无需落盘 |

参数默认值与 RapidOCR 一致：`limit_side_len=736`、`thresh=0.3`、`box_thresh=0.5`、`unclip_ratio=1.6`、`max_side_len=2000`、`text_score=0.5`、`rec_img_shape=3×48×320`，可在设置面板中调整。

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
- 视频识别依赖系统 `ffmpeg`/`ffprobe`，可在设置中指定 exe 路径；默认按 1 帧/秒抽帧，可调。
- 识别为单线程排队执行（同一时刻一张图），避免多任务抢占 CPU；批量任务按队列顺序处理并实时回报进度。
- 也支持把文件（或文件夹）作为命令行参数启动，例如 `CrOCR.exe D:\扫描件\`，会自动入队并开始识别，可用于文件关联。
- 若快捷键被其他软件占用，启动时会给出提示，可在设置里改成其他组合。

## 验证

```bash
cd src-tauri
cargo test                 # 单元测试 + 图片/PDF/OFD/截屏 端到端测试
cargo test --test ocr_smoke -- --nocapture   # 查看逐行识别结果
```

`tests/assets/sample.png|pdf|ofd` 为测试样例：图片与 PDF 走完整 OCR，OFD 走文本对象提取。

