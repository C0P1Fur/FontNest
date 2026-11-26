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
  /** 原图真实像素尺寸；解码完才有值 */
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null)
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
        context.imageSmoothingEnabled = false
        context.drawImage(image, 0, 0)
        pixels.current = context.getImageData(0, 0, canvas.width, canvas.height)
        setNatural({ width: image.naturalWidth, height: image.naturalHeight })
      })
      .catch(() => setError('无法读取这张图'))
  }, [png])

  /**
   * 显示倍率。
   *
   * 1:1 对正常截图刚好，但手机截的小图（比如 120×32）在 1:1 下根本点不准笔画。
   * 这里按"填满取色区"反推一个**整数**倍率：整数倍 + pixelated 渲染，
   * 每个源像素都是一个清晰的方块，不会糊成渐变，取色时反而更好瞄。
   */
  const scale = natural
    ? Math.max(1, Math.min(16, Math.floor(Math.min(680 / natural.width, 480 / natural.height))))
    : 1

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
    // 按显示尺寸换算回源像素：放大后照样点得准
    const x = clamp(
      Math.floor(((event.clientX - rect.left) / rect.width) * data.width),
      0,
      data.width - 1,
    )
    const y = clamp(
      Math.floor(((event.clientY - rect.top) / rect.height) * data.height),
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
          在下面的图上点一下文字笔画。区域 {width} × {height} px
          {scale > 1 ? `，已放大 ${scale}× 方便点选` : '，按原始像素显示'}。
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
              // 尺寸由倍率决定；窄图放大后仍按整数倍铺，像素块清晰可点
              style={
                natural
                  ? { width: natural.width * scale, height: natural.height * scale }
                  : undefined
              }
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
