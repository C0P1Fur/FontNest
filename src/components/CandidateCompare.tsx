import { useEffect, useRef } from 'react'
import { createPortal } from 'react-dom'

/**
 * 把某个候选字体的拟合墨迹，半透明投影到原图的同一位置上。
 *
 * 精排时每个候选都按自己的字号、字距、位移重画过同一段文字，落在一块比查询墨迹
 * 稍大的画布上。这块画布和"查询墨迹"共用同一套坐标，所以只要把它按原图位置摆回去，
 * 红线落在哪里就代表这个字体认为字该在哪里 —— 对不对得上一眼就能看出来。
 */

interface Props {
  /** 原图区域（base64 PNG，不含前缀） */
  base: string
  /** 原图区域尺寸（原图像素） */
  width: number
  height: number
  /** 候选的拟合墨迹（hex，1 位/像素） */
  mask: string
  canvasWidth: number
  canvasHeight: number
  /** 画布左上角在区域内的坐标，可能是负数（墨迹贴着边） */
  offsetX: number
  offsetY: number
  family: string
  score: number
  onClose: () => void
}

/** 把 hex 位图解码成一块 canvas：墨迹是红色、其余透明。 */
function drawMask(canvas: HTMLCanvasElement, hex: string, width: number, height: number) {
  const context = canvas.getContext('2d')
  if (!context) return

  const bytes = new Uint8Array(Math.ceil((width * height) / 8))
  for (let index = 0; index < bytes.length; index += 1) {
    bytes[index] = (nibble(hex, index * 2) << 4) | nibble(hex, index * 2 + 1)
  }

  const image = context.createImageData(width, height)
  for (let pixel = 0; pixel < width * height; pixel += 1) {
    const ink = (bytes[pixel >> 3] >> (pixel % 8)) & 1
    image.data[pixel * 4] = 230
    image.data[pixel * 4 + 1] = 57
    image.data[pixel * 4 + 2] = 70
    image.data[pixel * 4 + 3] = ink ? 235 : 0
  }
  context.putImageData(image, 0, 0)
}

function nibble(hex: string, index: number): number {
  const code = hex.charCodeAt(index)
  if (code >= 48 && code <= 57) return code - 48
  if (code >= 97 && code <= 102) return code - 87
  if (code >= 65 && code <= 70) return code - 55
  return 0
}

export function CandidateCompare({
  base,
  width,
  height,
  mask,
  canvasWidth,
  canvasHeight,
  offsetX,
  offsetY,
  family,
  score,
  onClose,
}: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    if (canvasRef.current) drawMask(canvasRef.current, mask, canvasWidth, canvasHeight)
  }, [mask, canvasWidth, canvasHeight])

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const percent = (value: number, total: number) => `${(value / Math.max(total, 1)) * 100}%`

  /*
   * 必须挂到 body 上，不能留在识别面板的 DOM 里。
   *
   * 面板自己也是 `.overlay > .modal`，而 `.overlay` 是 position: fixed。
   * 再把一个 fixed 浮层嵌进面板的 `.modal` 内部，它的定位基准就变成面板
   * 而不是视口 —— 表现就是"比较"弹框出现在面板顶部，而不是屏幕中央。
   *
   * portal 之后 DOM 在 body 下、React 树仍在面板里，所以还得 stopPropagation：
   * 否则点遮罩的事件会冒泡到面板的 onMouseDown，把整个识别面板一起关掉。
   */
  return createPortal(
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        event.stopPropagation()
        onClose()
      }}
    >
      <div
        className="modal compare-modal"
        role="dialog"
        aria-modal="true"
        aria-label={`${family} 的投影比较`}
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal-head">
          <h2>投影比较 · {family}</h2>
          <button type="button" className="modal-close" aria-label="关闭" onClick={onClose}>
            ✕
          </button>
        </header>

        <p className="compare-hint">
          红线是这个字体按自己的字号和字距重画同一段文字的结果，摆在原图上就是它认为字该在的位置。分数{' '}
          {Math.round(score * 100)}。
        </p>

        <div className="compare-stage" style={{ aspectRatio: `${width} / ${height}` }}>
          <img className="compare-base" src={`data:image/png;base64,${base}`} alt="原图区域" />
          <canvas
            ref={canvasRef}
            className="compare-mask"
            width={canvasWidth}
            height={canvasHeight}
            style={{
              left: percent(offsetX, width),
              top: percent(offsetY, height),
              width: percent(canvasWidth, width),
              height: percent(canvasHeight, height),
            }}
          />
        </div>
      </div>
    </div>,
    document.body,
  )
}
