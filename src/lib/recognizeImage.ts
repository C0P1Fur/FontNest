import { isWindows } from './platform'

export interface ImageRegion {
  x: number
  y: number
  width: number
  height: number
}

/** 灰度二值化里前景字是深还是浅；`auto` 沿用边框像素的自动判断。 */
export type MaskPolarity = 'auto' | 'dark' | 'light'

/** 墨迹生成方式：灰度二值化，或按 RGB 与背景色的差异分离。 */
export type MaskMethod = 'grayscale' | 'color'

export interface MaskOptions {
  method: MaskMethod
  polarity: MaskPolarity
  /** 颜色法里用户指定的**文字颜色**；null = 自动（按四边中位数估背景） */
  color: [number, number, number] | null
}

export const defaultMaskOptions: MaskOptions = {
  method: 'grayscale',
  polarity: 'auto',
  color: null,
}

/** `#rrggbb` → 三元组。格式不对时返回 null（调用方按"自动"处理）。 */
export function hexToRgb(hex: string): [number, number, number] | null {
  const match = /^#?([0-9a-f]{6})$/i.exec(hex.trim())
  if (!match) return null
  const value = Number.parseInt(match[1], 16)
  return [(value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff]
}

export function rgbToHex(rgb: [number, number, number]): string {
  return `#${rgb.map((channel) => channel.toString(16).padStart(2, '0')).join('')}`
}

/**
 * 已有识别结果是否已经对不上输入框里的文字。
 *
 * 候选是按"某段文字"渲染出来比对的：文字一改，字形结构、字宽、字距全变，
 * 旧结果连同叠图都不再成立。返回 true 表示这份结果该作废。
 */
export function isReportStale(reportText: string | null, current: string): boolean {
  if (reportText === null) return false
  return current.trim() !== reportText
}

/** 墨迹外接框，坐标相对当前掩膜区域（框选区域）。 */
export type InkBounds = ImageRegion

/** 识别前给用户确认的墨迹预览。 */
export interface InkPreview {
  /** 掩膜 PNG（base64，不含前缀）。墨迹是红色、其余透明。 */
  png: string
  /** 同一块区域的原始图像（base64 PNG），用于"透明投影到原图"比较。 */
  base: string
  /** 掩膜区域尺寸（原图像素）。PNG 可能被缩小过，界面按这个尺寸拉伸。 */
  width: number
  height: number
  bounds: InkBounds
  /** 实际采用的极性；null 表示这次不是按深浅区分的 */
  polarity: MaskPolarity | null
  /** 颜色法在自动模式下估到的背景色；手动指定文字颜色时为 null */
  background: [number, number, number] | null
}

// The core enables PNG/JPEG. The Windows desktop build also enables BMP via arboard.
export const recognizeImageExtensions = ['png', 'jpg', 'jpeg', ...(isWindows ? ['bmp'] : [])]
export const recognizeImageFormats = isWindows ? 'PNG / JPEG / BMP' : 'PNG / JPEG'

export function isRecognizeImageDrop(paths: string[]): boolean {
  if (paths.length !== 1) return false
  const extension = paths[0].match(/\.([a-z]+)$/i)?.[1]
  return extension !== undefined && recognizeImageExtensions.includes(extension.toLowerCase())
}
