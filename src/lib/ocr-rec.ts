export const REC_HEIGHT = 48
export const REC_MAX_WIDTH = 3200

export type OcrRequest = { png: ArrayBuffer; assets: string }
export type OcrResponse = { text: string } | { error: string }

export function recInput(rgba: Uint8ClampedArray, width: number) {
  const inputWidth = Math.max(320, Math.ceil(width / 8) * 8)
  const plane = inputWidth * REC_HEIGHT
  const tensor = new Float32Array(3 * plane)
  for (let y = 0; y < REC_HEIGHT; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const pixel = 4 * (y * width + x)
      const target = y * inputWidth + x
      tensor[target] = rgba[pixel + 2] / 127.5 - 1
      tensor[plane + target] = rgba[pixel + 1] / 127.5 - 1
      tensor[2 * plane + target] = rgba[pixel] / 127.5 - 1
    }
  }
  return { tensor, inputWidth }
}

/** Paddle's dictionary excludes the CTC blank (0) and the final ASCII space. */
export function decodeCtc(scores: Float32Array, dims: readonly number[], dictionary: readonly string[]): string {
  const [batch, steps, classes] = dims
  if (dims.length !== 3 || batch !== 1 || classes !== dictionary.length + 2 || scores.length !== steps * classes) {
    throw new Error('OCR 模型输出与字符表不匹配')
  }
  let previous = 0
  const text: string[] = []
  for (let step = 0; step < steps; step += 1) {
    const start = step * classes
    let best = 0
    for (let c = 1; c < classes; c += 1) {
      if (scores[start + c] > scores[start + best]) best = c
    }
    if (best > 0 && best !== previous) {
      text.push(best === classes - 1 ? ' ' : dictionary[best - 1])
    }
    previous = best
  }
  return text.join('').trim()
}
