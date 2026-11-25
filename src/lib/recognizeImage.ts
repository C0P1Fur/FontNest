import { isWindows } from './platform'

export interface ImageRegion {
  x: number
  y: number
  width: number
  height: number
}

// The core enables PNG/JPEG. The Windows desktop build also enables BMP via arboard.
export const recognizeImageExtensions = ['png', 'jpg', 'jpeg', ...(isWindows ? ['bmp'] : [])]
export const recognizeImageFormats = isWindows ? 'PNG / JPEG / BMP' : 'PNG / JPEG'

export function isRecognizeImageDrop(paths: string[]): boolean {
  if (paths.length !== 1) return false
  const extension = paths[0].match(/\.([a-z]+)$/i)?.[1]
  return extension !== undefined && recognizeImageExtensions.includes(extension.toLowerCase())
}
