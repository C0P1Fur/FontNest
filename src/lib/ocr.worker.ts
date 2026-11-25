import * as ort from 'onnxruntime-web/wasm'
import wasmUrl from 'onnxruntime-web/ort-wasm-simd-threaded.wasm?url'
import mjsUrl from 'onnxruntime-web/ort-wasm-simd-threaded.mjs?url'
import { decodeCtc, REC_HEIGHT, REC_MAX_WIDTH, recInput } from './ocr-rec'
import type { OcrRequest, OcrResponse } from './ocr-rec'

ort.env.wasm.numThreads = 1
ort.env.wasm.proxy = false
ort.env.wasm.wasmPaths = {
  wasm: new URL(wasmUrl, self.location.href).href,
  mjs: new URL(mjsUrl, self.location.href).href,
}

async function loadModel(assets: string) {
  const codes = await fetch(new URL('ppocrv5-mobile-rec.dict.json', assets))
  if (!codes.ok) throw new Error('无法加载 OCR 字符表')
  const dictionary: unknown = await codes.json()
  if (!Array.isArray(dictionary) || dictionary.length !== 18_383 || dictionary.some((entry) => typeof entry !== 'string')) {
    throw new Error('OCR 字符表无效')
  }
  const session = await ort.InferenceSession.create(new URL('ppocrv5-mobile-rec.onnx', assets).href, {
    executionProviders: ['wasm'],
  })
  return { session, dictionary: dictionary as string[] }
}

let model: ReturnType<typeof loadModel> | undefined

async function recognize({ png, assets }: OcrRequest): Promise<string> {
  const bitmap = await createImageBitmap(new Blob([png], { type: 'image/png' }))
  let input: ort.Tensor
  try {
    const width = Math.max(1, Math.ceil(bitmap.width * REC_HEIGHT / bitmap.height))
    if (width > REC_MAX_WIDTH) throw new Error('文字行过长，请截取较短的一行')
    const ctx = new OffscreenCanvas(width, REC_HEIGHT).getContext('2d', { willReadFrequently: true })
    if (!ctx) throw new Error('无法读取 OCR 图片')
    ctx.drawImage(bitmap, 0, 0, width, REC_HEIGHT)
    const pixels = ctx.getImageData(0, 0, width, REC_HEIGHT).data
    if (!pixels.some((value, index) => index > 3 && value !== pixels[index % 4])) return ''
    const { tensor, inputWidth } = recInput(pixels, width)
    input = new ort.Tensor('float32', tensor, [1, 3, REC_HEIGHT, inputWidth])
  } finally {
    bitmap.close()
  }
  try {
    const { session, dictionary } = await (model ??= loadModel(assets))
    const outputs = await session.run({ [session.inputNames[0]]: input })
    try {
      const output = outputs[session.outputNames[0]]
      if (!(output.data instanceof Float32Array)) throw new Error('OCR 模型输出格式无效')
      return decodeCtc(output.data, output.dims, dictionary)
    } finally {
      for (const output of Object.values(outputs)) output.dispose()
    }
  } finally {
    input.dispose()
  }
}

self.addEventListener('message', async (event: MessageEvent<OcrRequest>) => {
  let reply: OcrResponse
  try {
    reply = { text: await recognize(event.data) }
  } catch (error) {
    reply = { error: error instanceof Error ? error.message : String(error) }
  }
  self.postMessage(reply)
})
