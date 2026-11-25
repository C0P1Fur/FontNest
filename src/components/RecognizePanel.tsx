import { useEffect, useRef, useState } from 'react'
import type { RecognizeReport } from '../types/font'
import { ensureFace, faceFamily } from '../lib/fontFaces'
import { api, isTauriRuntime } from '../lib/ipc'
import { isMacOS } from '../lib/platform'
import { recognizeImageExtensions, recognizeImageFormats } from '../lib/recognizeImage'
import type {
  ImageRegion,
  InkBounds,
  InkPreview,
  MaskMethod,
  MaskOptions,
  MaskPolarity,
} from '../lib/recognizeImage'
import { InkConfirm } from './InkConfirm'
import { CandidateCompare } from './CandidateCompare'
import { useApp } from '../state/store'
import { RecognizeRegion } from './RecognizeRegion'

/**
 * 框选拖动的每一帧都会触发 onChange。等手停下来再算 ——
 * 否则一次拖动会排出十几条 OCR 请求和一串墨迹重算。
 */
const REGION_DEBOUNCE = 320

/** 以原生像素显示精排画布的二值墨迹。 */
function InkCanvas({ hex, width, height, label }: { hex: string; width: number; height: number; label: string }) {
  const ref = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const canvas = ref.current
    const ctx = canvas?.getContext('2d')
    if (!canvas || !ctx) return

    const bytes = new Uint8Array(Math.ceil((width * height) / 8))
    for (let index = 0; index < bytes.length; index += 1) {
      // 与后端 mask_hex 对应：每字节两个 hex 字符，高半字节在前
      bytes[index] = (nibble(hex, index * 2) << 4) | nibble(hex, index * 2 + 1)
    }

    const image = ctx.createImageData(width, height)
    for (let pixel = 0; pixel < width * height; pixel += 1) {
      const set = (bytes[pixel >> 3] >> (pixel % 8)) & 1
      const value = set ? 0 : 255 // 墨是黑、底是白
      image.data[pixel * 4] = value
      image.data[pixel * 4 + 1] = value
      image.data[pixel * 4 + 2] = value
      image.data[pixel * 4 + 3] = 255
    }
    ctx.putImageData(image, 0, 0)
  }, [hex, width, height])

  return (
    <canvas
      ref={ref}
      width={width}
      height={height}
      className="ink-canvas"
      role="img"
      aria-label={label}
    />
  )
}

function nibble(hex: string, index: number): number {
  const code = hex.charCodeAt(index)
  if (code >= 48 && code <= 57) return code - 48 // 0-9
  if (code >= 97 && code <= 102) return code - 87 // a-f
  if (code >= 65 && code <= 70) return code - 55 // A-F
  return 0
}

/**
 * 字体识别面板。
 *
 * 图片可以来自剪贴板、文件选择器或窗口拖放。
 * 文字仍然必须由用户输入 —— 模板匹配的前提就是知道画的是什么字，
 * 少这一项整个算法都不成立。所以这条链路上真正的成本是"打几个字"，
 * 不是"点按钮"，焦点一进来就该落在输入框上。
 */
export function RecognizePanel() {
  const open = useApp((state) => state.recognizeOpen)
  const close = useApp((state) => state.closeRecognize)
  const focusFont = useApp((state) => state.focusFont)
  const fonts = useApp((state) => state.fonts)
  const capture = useApp((state) => state.capture)
  const image = useApp((state) => state.recognizeImage)
  const dropError = useApp((state) => state.recognizeDropError)
  const selectImage = useApp((state) => state.selectRecognizeImage)
  const clearDropError = useApp((state) => state.clearRecognizeDropError)
  const appStatus = useApp((state) => state.appStatus)

  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)
  const [ocrStatus, setOcrStatus] = useState<'loading' | 'filled' | 'empty' | 'failed' | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [report, setReport] = useState<RecognizeReport | null>(null)
  const [region, setRegion] = useState<ImageRegion | null>(null)
  /** 第一阶段产物：墨迹预览。用户确认后才开始匹配。 */
  const [ink, setInk] = useState<InkPreview | null>(null)
  /** 用户调整后的墨迹边框（相对框选区域）。null 表示沿用检测到的外接框。 */
  const [inkBox, setInkBox] = useState<InkBounds | null>(null)
  const [inkBusy, setInkBusy] = useState(false)
  /** 正在做投影比较的候选 fontId；null 表示没打开 */
  const [comparing, setComparing] = useState<string | null>(null)
  /** 墨迹生成方式。 */
  const [method, setMethod] = useState<MaskMethod>('grayscale')
  /** 灰度法下前景是深还是浅；auto 由边框像素自动判断。 */
  const [polarity, setPolarity] = useState<MaskPolarity>('auto')
  /** 调试模式：带回原生精排画布。 */
  const [debug, setDebug] = useState(false)
  const inputRef = useRef<HTMLInputElement>(null)
  /** 最近一次 OCR 填进去的文字，记着它属于哪张图。用来区分"OCR 结果"和"用户自己改的"。 */
  const ocrSuggestion = useRef<{ image: string; text: string } | null>(null)
  /** 异步回调里要读到最新的输入内容，不能用闭包里那份快照。 */
  const textRef = useRef(text)
  textRef.current = text

  // 结果里每个字体都要有可用的 @font-face，才能用它自己的字形展示名字
  useEffect(() => {
    if (!report) return
    for (const candidate of report.candidates.slice(0, 8)) {
      const font = fonts.find((item) => item.id === candidate.fontId)
      if (font) ensureFace(font)
    }
  }, [report, fonts])

  useEffect(() => {
    if (!open) setText('')
    setRegion(null)
    setReport(null)
    setError(null)
    // 换图/重新打开都要从"确认墨迹"重新开始，不能沿用上一张的掩膜
    setInk(null)
    setInkBox(null)
    setComparing(null)
  }, [open, image, capture])

  useEffect(() => {
    if (!open || !image) {
      setOcrStatus(null)
      return
    }
    const controller = new AbortController()
    const { signal } = controller
    const canFill = () => !signal.aborted && useApp.getState().recognizeImage === image

    // 只对框选区域做 OCR（没有框选时就是整张图）。
    // 拖动框选时 region 每帧都在变，等手停下来再跑 —— 否则一次拖动会排十几条 OCR。
    const start = () => {
      setOcrStatus('loading')
      void (async () => {
        try {
          const { readScreenshotText } = await import('../lib/ocr')
          if (!canFill()) return
          const bytes = await api.readOcrImage(image.path, region)
          if (!canFill()) return
          const suggestion = await readScreenshotText(bytes, signal)
          if (!canFill()) return

          // 用户针对这张图改过的文字不能被覆盖；框选变化重新读出来的结果可以填回去。
          // 换图时旧文本不算"用户针对新图写的"，照常填入。
          const previous = ocrSuggestion.current
          const current = textRef.current
          const editedHere = previous?.image === image.path
          if (editedHere && current.trim() !== '' && current !== previous.text) {
            setOcrStatus(null)
            return
          }
          if (suggestion) {
            ocrSuggestion.current = { image: image.path, text: suggestion }
            setText(suggestion)
            setOcrStatus('filled')
          } else {
            setOcrStatus('empty')
          }
        } catch {
          if (canFill()) setOcrStatus('failed')
        }
      })()
    }

    const timer = setTimeout(start, region ? REGION_DEBOUNCE : 0)
    return () => {
      clearTimeout(timer)
      controller.abort()
    }
  }, [open, image, region])

  // 焦点直接进输入框。热键流程下用户的手还在键盘上，
  // 任何一次"再点一下"都会把 200ms 的捷径变成 2 秒的往返。
  useEffect(() => {
    if (open) inputRef.current?.focus()
  }, [open, image, capture])

  /**
   * 墨迹跟着图片、框选和生成方式实时更新，不需要用户点确认。
   *
   * 拖动框选时每帧都会触发，所以同样要防抖：等手停下来再算。
   * 重新生成期间**保留旧的墨迹**，避免面板一抖一抖地跳。
   *
   * 注意：这个 effect 必须放在 `if (!open) return` **之前**。
   * 放在之后会让打开/关闭时 hook 数量变化，React 直接抛 #310 白屏。
   */
  useEffect(() => {
    if (!open || !image) {
      setInk(null)
      setInkBusy(false)
      return
    }

    const requested = image.path
    const options: MaskOptions = { method, polarity }
    let cancelled = false

    const timer = setTimeout(() => {
      setInkBusy(true)
      void (async () => {
        try {
          const preview = await api.previewInk(requested, region, options)
          // 生成期间换了图/关了面板/改了参数，这批结果就是过期的
          if (cancelled || useApp.getState().recognizeImage?.path !== requested) return
          setInk(preview)
          setInkBox(preview.bounds)
          setError(null)
        } catch (cause) {
          if (cancelled || useApp.getState().recognizeImage?.path !== requested) return
          // 算不出墨迹（比如框选里没字）时把旧图收掉，否则会一直显示上一块
          setInk(null)
          setInkBox(null)
          setError(cause instanceof Error ? cause.message : String(cause))
        } finally {
          if (!cancelled) setInkBusy(false)
        }
      })()
    }, region ? REGION_DEBOUNCE : 0)

    return () => {
      cancelled = true
      clearTimeout(timer)
    }
  }, [open, image, region, method, polarity])

  const debugInk = report?.debug
  const hasSource = Boolean(capture) || Boolean(image)
  const fileName = image?.path.split(/[\\/]/).pop() ?? ''
  const hotkeyReady = appStatus?.hotkeyReady ?? false

  if (!open) {
    return null
  }

  async function pick() {
    if (!isTauriRuntime) return
    try {
      const { open: openDialog } = await import('@tauri-apps/plugin-dialog')
      const picked = await openDialog({
        multiple: false,
        directory: false,
        title: '选择包含文字的截图',
        filters: [{ name: '图片', extensions: recognizeImageExtensions }],
      })
      if (typeof picked === 'string' && picked) {
        selectImage(picked)
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  async function run() {
    if (!text.trim() || (!capture && !image) || busy) return

    const isCurrentSource = () => {
      const state = useApp.getState()
      return state.recognizeOpen && state.recognizeImage === image && state.capture === capture
    }

    setBusy(true)
    clearDropError()
    setError(null)
    setReport(null)
    try {
      const result = image
        ? await api.recognizeFonts(image.path, text, 8, debug, region, inkBox, maskOptions)
        : await api.recognizeFontsFromClipboard(text, 8, debug)
      if (isCurrentSource()) setReport(result)
    } catch (cause) {
      if (isCurrentSource()) setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  const maskOptions: MaskOptions = { method, polarity }

  /** 换生成方式或深浅：参数变了，上面的 effect 会自己重算。 */
  function changeOptions(patch: Partial<MaskOptions>) {
    if (patch.method) setMethod(patch.method)
    if (patch.polarity) setPolarity(patch.polarity)
    setReport(null)
  }

  return (
    <div className={image ? 'overlay recognize-overlay' : 'overlay'} onMouseDown={close}>
      <div
        className="modal modal-wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="recognize-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal-head">
          <h2 id="recognize-title">字体识别</h2>
          <button type="button" className="modal-close" aria-label="关闭" onClick={close}>
            ✕
          </button>
        </header>

        <p className="modal-note">
          {capture
            ? '已从剪贴板读到截图。输入图里显示的文字，FontNest 会在'
            : '选一张截图，输入图里显示的文字，FontNest 会在'}
          <b>本机全部字体</b>
          （包括还没安装的）里找出最像的几款。文字必须输对 —— 比对的前提就是知道画的是什么。
        </p>

        {capture ? (
          <div className="capture-row">
            {capture.preview ? (
              <img
                className="capture-preview"
                src={capture.preview}
                alt="剪贴板里的截图"
                title={`${capture.width} × ${capture.height}`}
              />
            ) : (
              <span className="capture-meta">
                {capture.width} × {capture.height}
              </span>
            )}
            <button
              type="button"
              className="dir-browse"
              onClick={() => {
                void pick()
              }}
              disabled={busy || !isTauriRuntime}
              title="换一张，改用文件里的图"
            >
              换成文件…
            </button>
          </div>
        ) : (
          <div className="pick-row">
            <button
              type="button"
              className="dir-browse"
              onClick={() => {
                void pick()
              }}
              disabled={busy || !isTauriRuntime}
              title={isTauriRuntime ? '选择图片文件' : '浏览器预览不支持'}
            >
              选择截图…
            </button>
            <span className="pick-path" title={image?.path} aria-live="polite">
              {fileName || '还没有选择图片'}
            </span>
          </div>
        )}

        {isTauriRuntime ? (
          <p className="image-drop-hint">可拖入一张 {recognizeImageFormats} 图片到窗口{hasSource ? '以替换当前截图' : ''}。</p>
        ) : null}

        {image ? (
          <RecognizeRegion
            image={image}
            region={region}
            disabled={busy}
            onChange={(next) => {
              // 框选变了就重跑 OCR（只看这块区域），结果由上面的 effect 填回输入框。
              // 这里不动文字：OCR 失败时用户原来的文本还在，不会白丢。
              setRegion(next)
              setReport(null)
              setError(null)
              // 墨迹由上面的 effect 自动重算；先留着旧的，避免面板在重算期间整块消失
            }}
          />
        ) : null}

        {/* 快捷键无效时必须说出来。静默失联会让用户以为功能坏了。 */}
        {hotkeyReady ? (
          <p className="hotkey-hint">
            {isMacOS ? (
              // macOS 的 ⇧⌘4 默认存到桌面，剪贴板里什么都没有；要多按一个 ⌃
              <>
                按 <kbd>⌃⇧⌘4</kbd> 框选截图到剪贴板，再按 <kbd>{appStatus?.hotkey}</kbd>{' '}
                直接打开这里
              </>
            ) : (
              <>
                随时可以截图后按 <kbd>{appStatus?.hotkey}</kbd> 直接打开这里
              </>
            )}
          </p>
        ) : (
          <p className="hotkey-hint is-warn">
            全局快捷键 <kbd>{appStatus?.hotkey || 'Ctrl+Alt+F'}</kbd>{' '}
            被其它程序占用了，暂时用不了。上面的按钮照样能选图识别；想恢复热键，关掉占用它的程序后重启
            FontNest。
          </p>
        )}

        {/* 墨迹怎么生成由用户决定：灰度压成一维亮度，颜色法保留三个分量 */}
        {image ? (
          <div className="ink-options">
            <label className="ink-method">
              <span>墨迹方式</span>
              <select
                value={method}
                disabled={busy || inkBusy}
                onChange={(event) => changeOptions({ method: event.target.value as MaskMethod })}
              >
                <option value="grayscale">灰度二值化</option>
                <option value="color">RGB 相似颜色</option>
              </select>
            </label>

            {/* 深浅只对灰度法有意义：颜色法看的是"离背景色多远" */}
            {method === 'grayscale' ? (
              <label className="ink-method">
                <span>前景字</span>
                <select
                  value={polarity}
                  disabled={busy || inkBusy}
                  onChange={(event) =>
                    changeOptions({ polarity: event.target.value as MaskPolarity })
                  }
                >
                  <option value="auto">自动识别</option>
                  <option value="dark">深色字</option>
                  <option value="light">浅色字</option>
                </select>
              </label>
            ) : null}
          </div>
        ) : null}

        {/*
          两步走：先出墨迹让用户确认（这一步不需要输入文字），
          确认之后再匹配字符。这样"参与比对的那块墨迹"是用户看过的。
        */}
        {ink ? (
          <InkConfirm
            preview={ink}
            box={inkBox}
            method={method}
            disabled={busy}
            onChange={(next) => {
              setInkBox(next)
              setReport(null)
            }}
          />
        ) : null}

        <form
          className="dir-form"
          onSubmit={(event) => {
            event.preventDefault()
            void run()
          }}
        >
          <input
            ref={inputRef}
            type="text"
            value={text}
            placeholder={region ? '输入框选区域内的文字' : '图里写的是什么？例如 Rag 8g'}
            aria-label={region ? '框选区域内的文字' : '截图中的文字'}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => setText(event.target.value)}
          />
          <button type="submit" disabled={busy || !hasSource || !text.trim()}>
            {busy ? '识别中…' : '开始匹配'}
          </button>
        </form>

        {ink ? (
          <p className="match-hint">
            墨迹跟着框选实时更新；方框里的部分参与匹配，拖动可以排除旁边的文字。
          </p>
        ) : null}

        {inkBusy ? (
          <p className="match-hint" role="status">
            正在生成墨迹…
          </p>
        ) : null}

        {/* 有框选时也会重跑 OCR，所以提示不能只在没框选时显示 */}
        {image && ocrStatus ? (
          <p className="match-hint" role="status">
            {{
              loading: '正在读取截图文字…也可以直接输入。',
              filled: '已填入 OCR 结果。核对并修正文字后，再开始识别字体。',
              empty: '没有读到文字，可以手动输入。',
              failed: 'OCR 未能读取截图，可以手动输入。',
            }[ocrStatus]}
          </p>
        ) : null}

        {/*
          调试图使用原生精排画布，可以滚动查看完整像素。
        */}
        <label className="ink-debug-toggle">
          <input
            type="checkbox"
            checked={debug}
            onChange={(event) => setDebug(event.target.checked)}
          />
          <span>调试：显示对齐后的墨迹图</span>
        </label>

        {report && debugInk ? (
          <div className="ink-debug">
            <figure className="ink-debug-query">
              <InkCanvas hex={debugInk.query} width={debugInk.width} height={debugInk.height} label="用户图处理后的墨迹" />
              <figcaption>查询图 · 精排参考</figcaption>
            </figure>

            <div className="ink-debug-list">
              {report.candidates.slice(0, 4).map((candidate, index) => {
                const font = fonts.find((item) => item.id === candidate.fontId)
                const mask = report.projection?.masks[index] ?? ''
                return (
                  <figure key={candidate.fontId}>
                    <InkCanvas
                      hex={mask}
                      width={debugInk.width}
                      height={debugInk.height}
                      label={`候选 ${index + 1} 处理后的墨迹`}
                    />
                    <figcaption>
                      {font?.family ?? candidate.fontId}
                      <b>{Math.round(candidate.score * 100)}</b>
                    </figcaption>
                  </figure>
                )
              })}
            </div>
          </div>
        ) : null}

        {/* 调试开关是"下一次识别"的参数；已经出结果时要知道得重跑一遍 */}
        {debug && report && !report.debug ? (
          <p className="match-hint">调试已打开：再点一次「开始识别」才会带出墨迹图。</p>
        ) : null}

        {busy ? <p className="match-hint">正在比对本机全部字体…</p> : null}

        {dropError || error ? (
          <p className="field-error" role="alert">
            {dropError ?? error}
          </p>
        ) : null}

        {report ? (
          <>
            <p className="match-hint">
              扫描 {report.considered} 个字体面，{report.eligible} 个可比对，精排 {report.refined} 个，墨迹 {report.inkWidth}×{report.inkHeight} px，
              耗时 {report.elapsedMs}ms
            </p>

            {report.candidates.length === 0 ? (
              <p className="dir-empty">没有找到候选，换个更大的截图或核对文字试试。</p>
            ) : (
              <ol className="match-list" aria-label="相对字形相似度排序">
                {report.candidates.map((candidate, index) => {
                  const font = fonts.find((item) => item.id === candidate.fontId)
                  const percent = Math.round(candidate.score * 100)
                  return (
                    <li key={candidate.fontId} className="match-row">
                      <span className="match-rank">{index + 1}</span>
                      <span
                        className="match-name"
                        style={font ? { fontFamily: faceFamily(font) } : undefined}
                        title={font?.family ?? candidate.fontId}
                      >
                        {font?.family ?? candidate.fontId}
                      </span>
                      <span className="match-score" title={`字号 ${candidate.renderPx} px · 重叠 ${candidate.iou.toFixed(3)} · 轮廓 ${candidate.contour.toFixed(3)} · 结构 ${candidate.structure.toFixed(3)} · 投影 ${candidate.projection.toFixed(3)}`}>
                        <span className="match-bar">
                          <i style={{ width: `${percent}%` }} />
                        </span>
                        <b>{percent}</b>
                      </span>
                      {/* 投影比较：把这个候选的拟合墨迹摆回原图上看对不对得上 */}
                      {ink && report.projection?.masks[index] ? (
                        <button
                          type="button"
                          className="dir-remove match-compare"
                          onClick={() => setComparing(candidate.fontId)}
                        >
                          比较
                        </button>
                      ) : null}
                      <button
                        type="button"
                        className="dir-remove"
                        onClick={() => {
                          // 必须清筛选：否则该字体可能不在可见集合里，
                          // 右侧详情会回落到列表第一个，用户看到的就不是识别结果
                          focusFont(candidate.fontId)
                          close()
                        }}
                      >
                        查看
                      </button>
                    </li>
                  )
                })}
              </ol>
            )}
          </>
        ) : null}

        {/*
          投影比较浮层。精排画布比查询墨迹四周各多 padding，
          所以画布左上角在区域里的坐标是 (inkX - padding, inkY - padding)。
        */}
        {comparing && ink && report?.projection
          ? (() => {
              const candidate = report.candidates.find((item) => item.fontId === comparing)
              const index = report.candidates.findIndex((item) => item.fontId === comparing)
              const mask = report.projection?.masks[index] ?? ''
              if (!candidate || !mask) return null
              const padding = Math.max(
                0,
                Math.round((report.projection!.width - report.inkWidth) / 2),
              )
              return (
                <CandidateCompare
                  base={ink.base}
                  width={ink.width}
                  height={ink.height}
                  mask={mask}
                  canvasWidth={report.projection!.width}
                  canvasHeight={report.projection!.height}
                  offsetX={report.inkX - padding}
                  offsetY={report.inkY - padding}
                  family={fonts.find((item) => item.id === candidate.fontId)?.family ?? candidate.fontId}
                  score={candidate.score}
                  onClose={() => setComparing(null)}
                />
              )
            })()
          : null}
      </div>
    </div>
  )
}
