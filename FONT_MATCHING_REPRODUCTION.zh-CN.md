# 从 FontFinderLocal 迁移截图字体识别到 FontNest

面向 **FontNest-one-shot 本地 `master`**。基线提交为 `25d38ca`，本指南对应在其上完成的识别迁移。FontNest 继续通过 Tauri 桌面和 Rust CLI 运行，直接比对本机字体，无需启动 FontFinderLocal 的 Python 服务。

迁移采用 FontFinderLocal 的分割与几何比对思路。对截图提取字形蒙版，将同一段原文用本地字体渲染，先全库粗筛，再在短名单中做有限对齐和精排。FontNest 保留原生 Swash、Tauri IPC 和字体库，同族候选仍合并。两套实现使用不同的渲染和像素处理库，分数与名次可能不同。

## 1. 在仓库根目录运行最小复现

Windows 示例需要 Rust MSVC、Windows SDK 和 C++ 构建工具。用 PowerShell 从仓库根目录运行。它将四个已有字体文件复制到独立临时目录，不安装字体，也不写真实字库配置。

```powershell
$previousFontNestSandbox = $env:FONTNEST_SANDBOX_DIR
$reproDir = Join-Path ([System.IO.Path]::GetTempPath()) ('fontnest-recognition-' + [guid]::NewGuid().ToString('N'))
$env:FONTNEST_SANDBOX_DIR = $reproDir

try {
    $fontDir = New-Item -ItemType Directory -Path (Join-Path $reproDir 'Fonts')
    foreach ($name in @('arial.ttf', 'arialbd.ttf', 'georgia.ttf', 'times.ttf')) {
        Copy-Item -LiteralPath (Join-Path $env:WINDIR "Fonts/$name") -Destination $fontDir.FullName -ErrorAction Stop
    }

    cargo build --locked -p fontnest-cli
    if ($LASTEXITCODE -ne 0) { throw 'CLI 编译失败' }

    $cli = '.\target\debug\fontnest-cli.exe'
    $query = Join-Path $reproDir 'query.png'
    & $cli render (Join-Path $fontDir.FullName 'arial.ttf') --text 'Rag 8g' --out $query
    if ($LASTEXITCODE -ne 0) { throw '参考图渲染失败' }

    & $cli recognize $query --text 'Rag 8g' --top 8 --debug
    if ($LASTEXITCODE -ne 0) { throw '识别失败' }
    Write-Host "参考图：$query"
} finally {
    $env:FONTNEST_SANDBOX_DIR = $previousFontNestSandbox
}
```

预期扫描 4 面、精排 4 面，得到 **Arial、Georgia、Times New Roman 三个家族**，Arial 居首。CLI 显示原始墨迹尺寸、候选字号、重叠、轮廓、结构、投影、宽高比差、字距和实例。调试输出标出精排画布尺寸，随后显示查询及前两名的终端缩略图。桌面调试直接绘制原生精排掩膜。系统缺少上述字体时，可替换为自己的 TTF/OTF，并用其中一款重新造图，验收以实际家族数为准。

不设置 `FONTNEST_SANDBOX_DIR` 时，CLI 使用正常本机字库。小目录的结果可用来验收接口和同族去重，本机全库则可验证粗筛压缩到短名单。性能测量使用 release 构建，例如：

```powershell
cargo run --release --locked -p fontnest-cli -- recognize $query --text 'Rag 8g' --top 8 --repeat 3
```

`--max N` 可将输入限制为字库前 N 面，用于局部排查。TTC/OTC 造图时用 `render --index N` 指定集合索引，可用 `fontnest-cli list` 查询对应的 `collectionIndex`。

## 2. 桌面端复现

按 [README 的源码构建步骤](README.md#从源码编译与运行) 准备 Node.js 24.x、pnpm 11、Rust MSVC、Windows SDK 与 WebView2，再执行：

```powershell
pnpm install --frozen-lockfile
pnpm desktop
```

1. 等字体扫描完成。点击顶栏 **字体识别**，将第 1 节的 `query.png` 拖入应用窗口，也可以点 **选择截图…**。拖入新图片会替换当前截图。选择自己截取的图片时，先在系统截图工具中选一行同一字体，留少量均匀背景。
2. 选择或拖入图片后，等待本地 OCR 填写候选文字。核对并修正为 `Rag 8g`，也可直接手动输入。勾选 **调试：显示对齐后的墨迹图**，再点击 **开始识别**。查看扫描、可比对和精排数量，以及最多 8 个去重后的家族。可滚动查看精排参考及前 4 个候选的原像素位图。结果上悬停可查看分项，点击 **查看** 仍进入 FontNest 原有字体详情。
3. 验证第二条入口时，先把截图复制到剪贴板，再按 Windows/Linux 的 `Ctrl+Alt+Q` 或 macOS 的 `⌃⌥Q`。在识别面板输入相同原文。两条入口都走同一识别核心，剪贴板原始像素留在 Rust 内存。
4. 如要使桌面和 CLI 使用同一个隔离字库，启动前在同一终端设置 `$env:FONTNEST_SANDBOX_DIR = $reproDir`，退出应用后恢复该变量。仅运行 `pnpm dev` 会打开浏览器预览，真实文件选择和识别需要 Tauri。

文件和 CLI 共用 PNG/JPEG 作为可复现输入。Windows 桌面依赖还启用了 BMP 解码；WebP 先转 PNG。字体匹配采用输入框里的最终文字，大小写、标点和空格应按图中原样填写。

选图和拖图共用 [PaddleOCR PP-OCRv5 Mobile REC](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec_onnx)。使用已经裁成一行的文字区域。REC 直接读这一行，截图裁剪由用户完成。模型、字符表和 ONNX Runtime Web WASM 均随应用打包，OCR 运行时无需联网。[资源来源与校验值](public/ocr/README.md)

图片经本地解码和 Tauri IPC 交给 [OCR Worker](src/lib/ocr.worker.ts)。Worker 等比缩放到 48 px 高，按需补齐宽度，转换成 BGR 浮点张量，运行 WASM 并以 CTC 解码。OCR 预处理只用于读字，字体匹配继续使用原始像素。用户编辑、切换图片或关闭面板后，迟到的 OCR 结果会被忽略。剪贴板入口可直接输入。

## 3. 迁移后的代码链路

- **入口**。桌面 [RecognizePanel.tsx](src/components/RecognizePanel.tsx) 经 [ipc.ts](src/lib/ipc.ts) 调用 `recognize_fonts` 或 `recognize_fonts_from_clipboard`。[commands.rs](src-tauri/src/commands.rs) 复制当前字体库后释放锁，在 `spawn_blocking` 中调用 Rust 核心。CLI 调用相同的 `recognize`，剪贴板走 `recognize_rgba`。核心接受 1–160 个 Unicode 字符，要求有非空白字符，拒绝换行和控制字符；正文不裁剪、不改大小写。
- **字体集合**。使用现有 [Library::scan](crates/fontnest-core/src/library.rs) 的系统、用户、自选目录和已下载本地库。TTF/OTF/TTC/OTC 延用 FontNest 的路径与集合索引，未安装但已入库的字体也参加。覆盖检查走 [assess.rs](crates/fontnest-core/src/assess.rs)，后端按被扫描的字体面计数；单个文件在识别阶段限 64 MiB。
- **渲染和调度**。 [recognize.rs](crates/fontnest-core/src/recognize.rs) 负责预处理、Swash 排版、并行渲染和粗筛/精排调度。[shape.rs](crates/fontnest-core/src/recognize/shape.rs) 负责归一化、对齐和评分。[CLI](crates/fontnest-cli/src/main.rs) 和 [前端类型](src/types/font.ts) 共享结果字段。IPC 返回精排画布的实际宽高和逐行打包的位图。最低位对应首个像素，末字节未用的高位补零。桌面按实际宽高绘制，CLI 仅为终端显示聚合到最多 96 列、27 行。

## 4. 逐步复现算法

### 图片和字体蒙版

1. 文件入口按内容识别图片，文件最大 20 MiB，解码前校验边长 2–10,000 和总像素不超过 2,000 万；应用 EXIF 方向。剪贴板同样校验尺寸。参考图保持解码后的像素网格。紧裁后的墨迹区域超过 50 万像素时提示重新裁图。
2. 有足够透明区域且同时存在低、高 alpha 像素时，以 alpha 大于 102 为墨迹；否则转灰度，取边框整数均值判断极性，使用 Otsu 最优两类均值的中点分割。边框均值大于 127 时用低于阈值的像素，其他情况取高于阈值的像素。紧裁到墨迹外接框，形状信息和原始宽高比一同保留。
3. 候选用同一原文，粗筛通过 Swash 在名义 96 px 排版，采用首个明确脚本和首个强方向。按排版输出 glyph、advance 和偏移渲染轮廓，重叠取最大覆盖率。输出边界随字形变化，单边上限 10,000 像素，单次栅格化的字形和输出各有 200 万像素预算。默认坐标和最多 6 个命名实例参与粗筛，实例过多时等距取样；排版和栅格化使用相同的轴坐标。

### 阶段一，全库粗筛

把参考与候选各自缩放到 256×64，采用三角滤波。成本为 `0.50 × (1 − 软 IoU) + 0.35 × 行列投影差 + 0.10 × 密度差 + 0.05 × 比例差`。比例差为绝对对数比例差，上限 1。每面选粗筛成本最低的实例，按成本升序和 FontNest ID 升序排队。通常取前 60 面。若前 60 面不能提供足够的不同字体族满足请求数量，继续扩展，最多 120 面。

### 阶段二，原始像素对齐与形状评分

- 参考蒙版按实际墨迹宽高创建画布，四周留 4–24 px，以墨迹高度的 10% 决定。文字多时通常更宽，实际宽度由字形、字距和文字决定。精排不重新采样参考图或候选图。
- 每面字号估计为 `96 × 参考墨迹高度 / 粗筛候选墨迹高度`。整像素试中心及 ±2.5%、±6%，字号限制 4–1024 px。每档直接用 Swash 重画轮廓。先用零字距选字号，再在该字号按比例试 ±3 px（以 96 px 计），参考中能分隔字符时加 ±1.5 px。非零字距应用在字符簇之间，并关闭可选连字。
- 每次试算以中心及邻近整数像素位置对齐。固定试一像素邻域，较高字形再试距中心 2–4 px 的邻域。用二值 IoU 选字号、字距和位移，超出画布的候选前景仍计入并集。之后只对选中位置计算完整分项。
- 整行得分为 **42% 重叠、30% 轮廓、16% 局部结构、12% 投影**。局部结构用 3×3 窗口按隔点位置采样。字符分割用于选择字距试算，不再把单字符缩到固定尺寸评分。最后扣 `min(0.04, 0.025 × abs(ln(候选宽高比 / 参考宽高比)))`。
- 最后按分数降序、FontNest ID 升序，再按不区分大小写的字体族名去重，截取所需数量。0–100 表示本次原文的相对形状得分，不能用于推断字体身份的概率。

## 5. 与来源方案的实现差异及验收

本次迁入自动预处理、全库粗筛、变体采样、字距与几何对齐以及分项精排。FontNest 使用 **Swash 与 Rust 图像处理**，粗筛仍使用三角插值，精排使用原始像素与重渲染候选。二值边界和采样 SSIM 与原方案的 Canny 和高斯 SSIM 有差异。原项目的手动透视/裁剪编辑器、替代填色蒙版、多档灵敏度、叠加和差异 PNG 导出未迁入。遇到复杂背景、透视或多行输入，先在外部截取或校正。

```powershell
cargo test --locked -p fontnest-core
cargo check --locked -p fontnest
pnpm typecheck
pnpm test
```

使用固定字库、查询图和原文比较迁移效果。用 `selftest --count 12 --seed 12345` 能检查合成图的回路，但它与识别使用同一个渲染器。可以另用浏览器、设计工具或其他渲染器生成已知字体的查询图，再记录同族 Top‑1/Top‑k 和耗时。真实截图准确率需要另行评测。中文/TTC 可使用 `msyh.ttc --index 1` 与原文 `永和九年`，候选中加入黑体和 Arial，检查缺字计数及微软雅黑家族的位置。

### 本次 Windows 验证

- 原样运行第 1 节命令，四面输出三个家族，Arial 排第一（0.986）。参考墨迹 295×89 px，精排与调试画布 311×105 px，候选字号 96 px。
- 同一参考图在本机全库扫描 442 面、436 面可比对、精排 60 面，Arial 仍排第一。
- 用 Windows GDI+ 独立绘制 Arial。26 px 和 125 px 的 `Rag 8g` 分别得到 80×24 和 395×116 px 的参考墨迹，均排第一。同样 26 px 的 `Rag 8g with detail` 增至 202×24 px，Arial 仍排第一。
- `msyh.ttc --index 1` 的 `永和九年` 样本中，微软雅黑与 Microsoft YaHei UI 都得 0.990。另有一项回归覆盖 3000 px 宽图片中的两条单像素笔画及无损对齐。
- 62 项 Rust 测试、79 项前端测试、桌面 Rust 编译检查、前端类型检查与生产构建通过。桌面选图与调试滚动未做窗口交互实测。
