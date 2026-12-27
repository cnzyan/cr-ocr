// 下载运行所需二进制资源（模型 / pdfium / onnxruntime），用于新克隆的仓库。
// 用法: npm run assets
import { createWriteStream, existsSync, mkdirSync, statSync } from "node:fs";
import { pipeline } from "node:stream/promises";
import { Readable } from "node:stream";
import { execFileSync } from "node:child_process";
import path from "node:path";
import os from "node:os";

const root = path.resolve(import.meta.dirname, "..");
const resDir = path.join(root, "src-tauri", "resources");
const modelsDir = path.join(resDir, "models");
const mobileDir = path.join(modelsDir, "mobile");
const serverDir = path.join(modelsDir, "server");
mkdirSync(mobileDir, { recursive: true });

// --server：额外下载高精度（服务器版）模型，约 200 MB
const withServer = process.argv.includes("--server");
// --gpu：额外提取 DirectML.dll（GPU 加速用，来自 onnxruntime-node 包）
const withGpu = process.argv.includes("--gpu");

const ASSETS = [
  {
    name: "检测模型 ch_PP-OCRv4_det_infer.onnx",
    dest: path.join(mobileDir, "det.onnx"),
    size: 4_745_517,
    urls: [
      "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
      "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
    ],
  },
  {
    name: "识别模型 ch_PP-OCRv4_rec_infer.onnx",
    dest: path.join(mobileDir, "rec.onnx"),
    size: 10_857_958,
    urls: [
      "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
      "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
    ],
  },
  {
    name: "方向分类模型 ch_ppocr_mobile_v2.0_cls_infer.onnx",
    dest: path.join(mobileDir, "cls.onnx"),
    size: 585_532,
    urls: [
      "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_ppocr_mobile_v2.0_cls_infer.onnx",
      "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_ppocr_mobile_v2.0_cls_infer.onnx",
    ],
  },
  {
    name: "pdfium.dll",
    dest: path.join(resDir, "pdfium.dll"),
    url: "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8230/pdfium-win-x64.tgz",
    archive: "tgz",
    member: "bin/pdfium.dll",
  },
  {
    name: "onnxruntime.dll",
    dest: path.join(resDir, "onnxruntime.dll"),
    url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip",
    archive: "zip",
    member: "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll",
  },
];

const SERVER_ASSETS = [
  {
    name: "高精度检测模型 det.onnx",
    dest: path.join(serverDir, "det.onnx"),
    size: 113_352_104,
    urls: [
      "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_server_infer.onnx",
      "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_server_infer.onnx",
    ],
  },
  {
    name: "高精度识别模型 rec.onnx",
    dest: path.join(serverDir, "rec.onnx"),
    size: 90_530_732,
    urls: [
      "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx",
      "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx",
    ],
  },
];

async function download(url, dest) {
  const resp = await fetch(url, { redirect: "follow" });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  await pipeline(Readable.fromWeb(resp.body), createWriteStream(dest));
}

const ALL_ASSETS = withServer ? [...ASSETS, ...SERVER_ASSETS] : ASSETS;
if (withServer) mkdirSync(serverDir, { recursive: true });

for (const asset of ALL_ASSETS) {
  if (existsSync(asset.dest) && (!asset.size || statSync(asset.dest).size === asset.size)) {
    console.log(`✓ 已存在 ${asset.name}`);
    continue;
  }
  if (asset.archive) {
    const tmpArchive = path.join(os.tmpdir(), `crocr-${Date.now()}.${asset.archive}`);
    console.log(`↓ ${asset.name} ...`);
    await download(asset.url, tmpArchive);
    const outDir = path.join(os.tmpdir(), `crocr-${Date.now()}`);
    mkdirSync(outDir, { recursive: true });
    execFileSync("tar", ["-xf", tmpArchive, "-C", outDir], { stdio: "inherit" });
    const extracted = path.join(outDir, asset.member);
    execFileSync("cmd", ["/c", "copy", "/Y", extracted, asset.dest], { stdio: "inherit" });
    console.log(`✓ ${asset.name}`);
    continue;
  }
  let ok = false;
  for (const url of asset.urls ?? [asset.url]) {
    try {
      console.log(`↓ ${asset.name} from ${new URL(url).host} ...`);
      await download(url, asset.dest);
      ok = true;
      break;
    } catch (err) {
      console.warn(`  失败: ${err.message}`);
    }
  }
  if (!ok) {
    console.error(`✗ ${asset.name} 下载失败，请手动放置到 ${asset.dest}`);
    process.exitCode = 1;
  } else {
    console.log(`✓ ${asset.name}`);
  }
}

if (withGpu) {
  const dest = path.join(resDir, "DirectML.dll");
  if (existsSync(dest)) {
    console.log("✓ 已存在 DirectML.dll");
  } else {
    console.log("↓ DirectML.dll（来自 onnxruntime-node，约 115 MB）...");
    const tgz = path.join(os.tmpdir(), `ort-node-${Date.now()}.tgz`);
    await download("https://registry.npmjs.org/onnxruntime-node/-/onnxruntime-node-1.31.1.tgz", tgz);
    const outDir = path.join(os.tmpdir(), `ort-node-${Date.now()}`);
    mkdirSync(outDir, { recursive: true });
    execFileSync("tar", ["-xzf", tgz, "-C", outDir], { stdio: "inherit" });
    const src = path.join(outDir, "package", "bin", "napi-v6", "win32", "x64");
    for (const name of ["DirectML.dll", "dxcompiler.dll"]) {
      const from = path.join(src, name);
      if (existsSync(from)) {
        execFileSync("cmd", ["/c", "copy", "/Y", from, path.join(resDir, name)], { stdio: "inherit" });
        console.log(`✓ ${name}`);
      }
    }
  }
}

console.log("\n资源准备完成。npm run app:dev 启动开发版。");
