import { useEffect, useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import { api } from '../lib/ipc'
import type { ImageRegion } from '../lib/recognizeImage'

const corners = ['nw', 'ne', 'sw', 'se'] as const
type Corner = (typeof corners)[number]
type Point = { x: number; y: number }
type Size = { width: number; height: number }
type Gesture =
  | { id: number; kind: 'draw'; start: Point; previous: ImageRegion | null }
  | { id: number; kind: 'move' | Corner; start: Point; previous: ImageRegion }

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(value, max))

function imagePoint(event: PointerEvent, stage: HTMLDivElement, size: Size): Point {
  const rect = stage.getBoundingClientRect()
  return {
    x: clamp(Math.round((event.clientX - rect.left) * size.width / rect.width), 0, size.width),
    y: clamp(Math.round((event.clientY - rect.top) * size.height / rect.height), 0, size.height),
  }
}

const coordinates = [
  ['x', '左', '左边距'],
  ['y', '上', '上边距'],
  ['width', '宽', '宽度'],
  ['height', '高', '高度'],
] as const

export function RecognizeRegion({
  image, previewUrl, previewSize, region, disabled, onChange,
}: {
  /** 文件来源：按路径向 Rust 要预览 */
  image?: { path: string }
  /** 剪贴板来源：直接给一张已生成的预览图（blob/data URL） */
  previewUrl?: string
  /** 预览图被缩过时，用它告诉组件"真实像素尺寸"，否则框选坐标会算错 */
  previewSize?: Size
  region: ImageRegion | null
  disabled: boolean
  onChange: (region: ImageRegion | null) => void
}) {
  const [url, setUrl] = useState<string | null>(null)
  const [loaded, setLoaded] = useState<Size | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [zoom, setZoom] = useState(1)
  const stageRef = useRef<HTMLDivElement>(null)
  const gesture = useRef<Gesture | null>(null)
  const size = previewSize ?? loaded

  useEffect(() => {
    let active = true
    let objectUrl: string | undefined
    setPreviewError(null)
    setZoom(1)
    gesture.current = null

    if (previewUrl) {
      setLoaded(null)
      setUrl(previewUrl)
      return
    }
    if (!image) {
      setUrl(null)
      setLoaded(null)
      return
    }

    setUrl(null)
    setLoaded(null)
    api.recognizeImagePreview(image.path).then((png) => {
      if (!active) return
      objectUrl = URL.createObjectURL(new Blob([png], { type: 'image/png' }))
      setUrl(objectUrl)
    }).catch((cause: unknown) => {
      if (active) setPreviewError(cause instanceof Error ? cause.message : String(cause))
    })
    return () => {
      active = false
      if (objectUrl) URL.revokeObjectURL(objectUrl)
    }
  }, [image, previewUrl])

  function start(event: PointerEvent<HTMLDivElement>, kind: Gesture['kind']) {
    const stage = stageRef.current
    if (!stage || !size || disabled || event.button !== 0 || gesture.current) return
    if (kind !== 'draw' && !region) return
    event.preventDefault()
    event.stopPropagation()
    const point = imagePoint(event, stage, size)
    const id = event.pointerId
    stage.setPointerCapture(id)
    if (kind === 'draw') {
      gesture.current = { id, kind, start: point, previous: region }
    } else if (region) {
      gesture.current = { id, kind, start: point, previous: region }
    }
  }

  function update(event: PointerEvent<HTMLDivElement>) {
    const active = gesture.current
    if (!active || active.id !== event.pointerId || !size || disabled) return
    const { x, y } = imagePoint(event, event.currentTarget, size)

    if (active.kind === 'draw') {
      const { start } = active
      const width = Math.abs(start.x - x)
      const height = Math.abs(start.y - y)
      onChange(width && height ? { x: Math.min(start.x, x), y: Math.min(start.y, y), width, height } : active.previous)
      return
    }

    const { previous, start } = active
    const dx = x - start.x
    const dy = y - start.y
    if (active.kind === 'move') {
      onChange({
        ...previous,
        x: clamp(previous.x + dx, 0, size.width - previous.width),
        y: clamp(previous.y + dy, 0, size.height - previous.height),
      })
      return
    }

    const right = previous.x + previous.width
    const bottom = previous.y + previous.height
    const west = active.kind.endsWith('w')
    const north = active.kind.startsWith('n')
    const left = west ? clamp(previous.x + dx, 0, right - 1) : previous.x
    const top = north ? clamp(previous.y + dy, 0, bottom - 1) : previous.y
    const nextRight = west ? right : clamp(right + dx, left + 1, size.width)
    const nextBottom = north ? bottom : clamp(bottom + dy, top + 1, size.height)
    onChange({
      x: left,
      y: top,
      width: nextRight - left,
      height: nextBottom - top,
    })
  }

  if (previewError) return <p className="field-error" role="alert">图片预览失败：{previewError}</p>
  if (!url) return <p className="match-hint" role="status">正在载入图片预览…</p>

  const limits = size && region ? {
    x: size.width - region.width,
    y: size.height - region.height,
    width: size.width - region.x,
    height: size.height - region.y,
  } : null

  return (
    <section className="recognize-region" aria-label="框选文字">
      <div className="region-toolbar">
        <strong>框选文字</strong>
        <label>
          缩放
          <select value={zoom} disabled={!size || disabled} onChange={(event) => setZoom(Number(event.target.value))}>
            <option value={1}>适应窗口</option>
            <option value={2}>2×</option>
            <option value={4}>4×</option>
          </select>
        </label>
        <button
          type="button"
          className="dir-browse"
          disabled={!size || disabled}
          onClick={() => {
            if (size) onChange(region ? null : { x: 0, y: 0, ...size })
          }}
        >
          {region ? '使用整图' : '创建选区'}
        </button>
      </div>
      <div className="region-viewport">
        <div
          ref={stageRef}
          className="region-stage"
          style={size ? {
            width: `calc(${zoom} * min(100cqw, ${size.width}px, ${34 * size.width / size.height}vh))`,
          } : undefined}
          onPointerDown={(event) => start(event, 'draw')}
          onPointerMove={update}
          onPointerUp={(event) => {
            if (gesture.current?.id !== event.pointerId) return
            update(event)
            gesture.current = null
          }}
          onLostPointerCapture={(event) => {
            const active = gesture.current
            if (active?.id !== event.pointerId) return
            gesture.current = null
            onChange(active.previous)
          }}
        >
          <img
            src={url}
            alt="待识别截图"
            draggable={false}
            onLoad={(event) => {
              const { naturalWidth: width, naturalHeight: height } = event.currentTarget
              setLoaded({ width, height })
            }}
            onError={() => setPreviewError('无法显示这张图片')}
          />
          {size && region ? (
            <div
              className="region-box"
              aria-hidden="true"
              style={{
                left: `${100 * region.x / size.width}%`,
                top: `${100 * region.y / size.height}%`,
                width: `${100 * region.width / size.width}%`,
                height: `${100 * region.height / size.height}%`,
              }}
              onPointerDown={(event) => start(event, 'move')}
            >
              {corners.map((corner) => (
                <div key={corner} className={`region-handle region-handle-${corner}`} onPointerDown={(event) => start(event, corner)} />
              ))}
            </div>
          ) : null}
        </div>
      </div>
      {region && limits ? (
        <div className="region-coordinates" role="group" aria-label="选区像素坐标">
          {coordinates.map(([field, label, name]) => {
            const min = field === 'x' || field === 'y' ? 0 : 1
            return (
              <label key={field}>
                {label}
                <input
                  key={region[field]}
                  type="number"
                  aria-label={`${name}（像素）`}
                  min={min}
                  max={limits[field]}
                  step={1}
                  disabled={disabled}
                  defaultValue={region[field]}
                  onBlur={(event) => {
                    const value = event.currentTarget.valueAsNumber
                    const next = Number.isFinite(value) ? clamp(Math.round(value), min, limits[field]) : region[field]
                    event.currentTarget.value = String(next)
                    if (next !== region[field]) onChange({ ...region, [field]: next })
                  }}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') event.currentTarget.blur()
                  }}
                />
              </label>
            )
          })}
          <span>px</span>
        </div>
      ) : null}
    </section>
  )
}
