import { useEffect, useRef, useState } from 'react'
import type { InkBounds, InkPreview, MaskMethod } from '../lib/recognizeImage'

/**
 * 墨迹确认：把识别出来的掩膜显示出来，并允许用户调整要参与匹配的边框。
 *
 * 边框坐标一律用掩膜区域坐标（`preview.width` × `preview.height`），
 * 显示尺寸怎么缩放都不影响结果。
 */

type Corner = 'nw' | 'ne' | 'sw' | 'se'

interface Point {
  x: number
  y: number
}

type Gesture =
  | { kind: 'draw'; start: Point }
  | { kind: 'move'; start: Point; before: InkBounds }
  | { kind: 'resize'; start: Point; before: InkBounds; corner: Corner }

interface Props {
  preview: InkPreview
  box: InkBounds | null
  /** 用了哪种生成方式，决定头部那行说明怎么写 */
  method: MaskMethod
  /** 吸色模式：点图面取的是颜色，不是拖框 */
  sampling?: boolean
  onSample?: (rgb: [number, number, number]) => void
  disabled?: boolean
  onChange: (box: InkBounds) => void
}

const MIN_SIZE = 4

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), max)

export function InkConfirm({
  preview, box, method, sampling, onSample, disabled, onChange,
}: Props) {
  const stageRef = useRef<HTMLDivElement>(null)
  const gesture = useRef<Gesture | null>(null)
  /** 原图解码缓存：吸色要读它的像素，每次点击都重新解码太浪费 */
  const baseImage = useRef<HTMLImageElement | null>(null)
  /** 把墨迹半透明压回原图，肉眼确认"抽出来的墨"和"真实的字"对不对得上 */
  const [compare, setCompare] = useState(false)

  const { width, height } = preview
  const current = box ?? preview.bounds

  // 换了区域就作废缓存，否则吸到的是上一张图的颜色
  useEffect(() => {
    baseImage.current = null
  }, [preview.base])

  // 颜色法没有"深浅"，说明文字要跟着换，否则会显示成"透明背景"
  const source = method === 'color'
    ? '按颜色区分'
    : preview.polarity
      ? preview.polarity === 'dark'
        ? '深色字'
        : '浅色字'
      : '透明背景'

  function toRegion(event: React.PointerEvent): Point {
    const rect = stageRef.current?.getBoundingClientRect()
    if (!rect || rect.width === 0 || rect.height === 0) return { x: 0, y: 0 }
    return {
      x: clamp(Math.round(((event.clientX - rect.left) * width) / rect.width), 0, width),
      y: clamp(Math.round(((event.clientY - rect.top) * height) / rect.height), 0, height),
    }
  }

  function begin(event: React.PointerEvent, kind: Gesture['kind'], corner?: Corner) {
    if (disabled) return
    event.preventDefault()
    event.stopPropagation()
    // 吸色模式下，点图面是取颜色，不拖框
    if (sampling) {
      void sample(event)
      return
    }
    const start = toRegion(event)
    if (kind === 'draw') {
      gesture.current = { kind, start }
    } else {
      gesture.current = { kind, start, before: current, ...(corner ? { corner } : {}) } as Gesture
    }
  }

  /** 从**原图**（不是掩膜）上读一个像素，作为文字颜色。 */
  async function sample(event: React.PointerEvent) {
    const stage = stageRef.current
    if (!stage || !onSample) return

    if (!baseImage.current) {
      const image = new Image()
      image.src = `data:image/png;base64,${preview.base}`
      try {
        await image.decode()
      } catch {
        return
      }
      baseImage.current = image
    }
    const image = baseImage.current
    const canvas = document.createElement('canvas')
    canvas.width = image.naturalWidth
    canvas.height = image.naturalHeight
    const context = canvas.getContext('2d')
    if (!context) return
    context.drawImage(image, 0, 0)

    const rect = stage.getBoundingClientRect()
    if (rect.width === 0 || rect.height === 0) return
    const x = clamp(
      Math.floor(((event.clientX - rect.left) / rect.width) * canvas.width),
      0,
      canvas.width - 1,
    )
    const y = clamp(
      Math.floor(((event.clientY - rect.top) / rect.height) * canvas.height),
      0,
      canvas.height - 1,
    )
    const [r, g, b] = context.getImageData(x, y, 1, 1).data
    onSample([r, g, b])
  }

  function update(event: React.PointerEvent) {
    const active = gesture.current
    if (!active) return
    const point = toRegion(event)

    if (active.kind === 'draw') {
      const x = Math.min(active.start.x, point.x)
      const y = Math.min(active.start.y, point.y)
      const w = Math.abs(point.x - active.start.x)
      const h = Math.abs(point.y - active.start.y)
      if (w >= MIN_SIZE && h >= MIN_SIZE) onChange({ x, y, width: w, height: h })
      return
    }

    if (active.kind === 'move') {
      onChange({
        ...active.before,
        x: clamp(active.before.x + point.x - active.start.x, 0, width - active.before.width),
        y: clamp(active.before.y + point.y - active.start.y, 0, height - active.before.height),
      })
      return
    }

    const { before, corner } = active
    const onLeft = corner === 'nw' || corner === 'sw'
    const onTop = corner === 'nw' || corner === 'ne'
    const right = before.x + before.width
    const bottom = before.y + before.height

    const nextLeft = onLeft ? clamp(point.x, 0, right - MIN_SIZE) : before.x
    const nextTop = onTop ? clamp(point.y, 0, bottom - MIN_SIZE) : before.y
    const nextRight = onLeft ? right : clamp(point.x, nextLeft + MIN_SIZE, width)
    const nextBottom = onTop ? bottom : clamp(point.y, nextTop + MIN_SIZE, height)
    onChange({
      x: nextLeft,
      y: nextTop,
      width: nextRight - nextLeft,
      height: nextBottom - nextTop,
    })
  }

  function end() {
    gesture.current = null
  }

  const percent = (value: number, total: number) => `${(value / Math.max(total, 1)) * 100}%`

  // 区域很窄很高时（比如竖排文字），按高度上限反推宽度，避免把面板撑爆。
  // 关键是要保持和掩膜完全相同的比例，否则方框的位置全是错的。
  const maxHeight = 220
  const stageWidth = height > maxHeight ? `${Math.round((width / height) * maxHeight)}px` : '100%'

  return (
    <section className="ink-confirm" aria-label="墨迹确认">
      <div className="ink-confirm-head">
        <span>
          检测到的墨迹
          <b>{source}</b>
        </span>
        <span className="ink-confirm-actions">
          <span className="ink-confirm-size">
            {current.width} × {current.height}
          </span>
          <button
            type="button"
            className={compare ? 'ink-compare is-on' : 'ink-compare'}
            aria-pressed={compare}
            onClick={() => setCompare((value) => !value)}
          >
            {compare ? '只看墨迹' : '叠到原图比较'}
          </button>
        </span>
      </div>

      <div
        ref={stageRef}
        className={
          disabled
            ? 'ink-stage is-disabled'
            : sampling
              ? 'ink-stage is-sampling'
              : 'ink-stage'
        }
        style={{ width: stageWidth, aspectRatio: `${width} / ${height}` }}
        onPointerDown={(event) => begin(event, 'draw')}
        onPointerMove={update}
        onPointerUp={end}
        onPointerCancel={end}
      >
        {/* 叠图模式下先用原图铺底，再把墨迹半透明压上去 */}
        {compare ? (
          <img
            className="ink-layer is-base"
            src={`data:image/png;base64,${preview.base}`}
            alt="原图区域"
            draggable={false}
          />
        ) : null}
        <img
          className={compare ? 'ink-layer is-mask is-projected' : 'ink-layer is-mask'}
          src={`data:image/png;base64,${preview.png}`}
          alt="检测到的墨迹"
          draggable={false}
        />
        <div
          className="ink-box"
          style={{
            left: percent(current.x, width),
            top: percent(current.y, height),
            width: percent(current.width, width),
            height: percent(current.height, height),
          }}
          onPointerDown={(event) => begin(event, 'move')}
        >
          {(['nw', 'ne', 'sw', 'se'] as Corner[]).map((corner) => (
            <span
              key={corner}
              className={`ink-handle is-${corner}`}
              onPointerDown={(event) => begin(event, 'resize', corner)}
            />
          ))}
        </div>
      </div>
    </section>
  )
}
