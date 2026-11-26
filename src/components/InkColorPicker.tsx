import { useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

/**
 * 吸色浮层：把区域原图按 1:1 像素铺出来，点哪取哪。
 *
 * 为什么不复用墨迹预览那块图面：那里同时承担"拖框调整范围"，
 * 两种点击语义叠在一起会互相抢事件，用户点不准也说不清自己在干什么。
 * 单独弹一层，语义唯一：点一下 = 取这个像素的颜色。
 *
 * 用 portal 挂到 body —— 面板本身是 position: fixed 的浮层，
 * 嵌进去的第二个固定层会被定位到面板内部（之前"比较"弹框就栽在这）。
 */

interface Props {
  /** 原图区域（base64 PNG，不含前缀） */
  png: string
  /** 区域尺寸（原图像素），用于提示 */
  width: number
  height: number
  onPick: (rgb: [number, number, number]) => void
  onClose: () => void
}

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), max)

const toHex = (rgb: [number, number, number]) =>
  `#${rgb.map((channel) => channel.toString(16).padStart(2, '0')).join('')}`

export function InkColorPicker({ png, width, height, onPick, onClose }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  /** 整张图的像素，解码一次后悬停/点击都只是数组下标 */
  const pixels = useRef<ImageData | null>(null)
  const size = useRef({ width: 0, height: 0 })
  const [hover, setHover] = useState<[number, number, number] | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    const canvas = canvasRef.current
    const context = canvas?.getContext('2d')
    if (!canvas || !context) return

    const image = new Image()
    image.src = `data:image/png;base64,${png}`
    image
      .decode()
      .then(() => {
        canvas.width = image.naturalWidth
        canvas.height = image.naturalHeight
        size.current = { width: image.naturalWidth, height: image.naturalHeight }
        context.imageSmoothingEnabled = false
        context.drawImage(image, 0, 0)
        pixels.current = context.getImageData(0, 0, canvas.width, canvas.height)
      })
      .catch(() => setError('无法读取这张图'))
  }, [png])

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  function colorAt(event: React.PointerEvent<HTMLCanvasElement> | React.MouseEvent<HTMLCanvasElement>): [number, number, number] | null {
    const data = pixels.current
    if (!data) return null
    const rect = event.currentTarget.getBoundingClientRect()
    if (rect.width === 0 || rect.height === 0) return null
    // 画布按 1:1 显示，这里仍然走比例换算，缩放窗口时也不会错位
    const x = clamp(
      Math.floor(((event.clientX - rect.left) / rect.width) * size.current.width),
      0,
      data.width - 1,
    )
    const y = clamp(
      Math.floor(((event.clientY - rect.top) / rect.height) * size.current.height),
      0,
      data.height - 1,
    )
    const offset = (y * data.width + x) * 4
    return [data.data[offset], data.data[offset + 1], data.data[offset + 2]]
  }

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
        className="modal pick-modal"
        role="dialog"
        aria-modal="true"
        aria-label="吸取文字颜色"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal-head">
          <h2>吸取文字颜色</h2>
          <button type="button" className="modal-close" aria-label="关闭" onClick={onClose}>
            ✕
          </button>
        </header>

        <p className="pick-hint">
          在下面的图上点一下文字笔画。区域 {width} × {height} px，按原始像素显示。
          {hover ? (
            <span className="pick-hover">
              <i style={{ background: toHex(hover) }} aria-hidden="true" />
              {toHex(hover)}
            </span>
          ) : null}
        </p>

        {error ? (
          <p className="field-error">{error}</p>
        ) : (
          <div className="pick-stage">
            <canvas
              ref={canvasRef}
              className="pick-canvas"
              onPointerMove={(event) => setHover(colorAt(event))}
              onPointerLeave={() => setHover(null)}
              onClick={(event) => {
                const rgb = colorAt(event)
                if (rgb) onPick(rgb)
              }}
            />
          </div>
        )}
      </div>
    </div>,
    document.body,
  )
}
