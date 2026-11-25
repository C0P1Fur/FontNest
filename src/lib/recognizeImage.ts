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
}

export const defaultMaskOptions: MaskOptions = { method: 'grayscale', polarity: 'auto' }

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
}

// The core enables PNG/JPEG. The Windows desktop build also enables BMP via arboard.
export const recognizeImageExtensions = ['png', 'jpg', 'jpeg', ...(isWindows ? ['bmp'] : [])]
export const recognizeImageFormats = isWindows ? 'PNG / JPEG / BMP' : 'PNG / JPEG'

export function isRecognizeImageDrop(paths: string[]): boolean {
  if (paths.length !== 1) return false
  const extension = paths[0].match(/\.([a-z]+)$/i)?.[1]
  return extension !== undefined && recognizeImageExtensions.includes(extension.toLowerCase())
}
