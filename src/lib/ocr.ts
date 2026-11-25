import type { OcrRequest, OcrResponse } from './ocr-rec'

let worker: Worker | undefined
let queue = Promise.resolve()

function requestOcr(engine: Worker, png: ArrayBuffer): Promise<string> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => fail(new Error('OCR 超时')), 30_000)
    function cleanup() {
      clearTimeout(timer)
      engine.onmessage = null
      engine.onerror = null
      engine.onmessageerror = null
    }
    function fail(error: unknown) {
      cleanup()
      reject(error)
    }
    engine.onmessage = ({ data }: MessageEvent<OcrResponse>) => {
      cleanup()
      if ('text' in data) resolve(data.text)
      else reject(new Error(data.error))
    }
    engine.onerror = (event) => fail(new Error(event.message || 'OCR Worker 无法启动'))
    engine.onmessageerror = () => fail(new Error('无法读取 OCR Worker 的结果'))

    const request: OcrRequest = { png, assets: new URL('ocr/', document.baseURI).href }
    try {
      engine.postMessage(request, [png])
    } catch (error) {
      fail(error)
    }
  })
}

/** One worker runs one model invocation at a time. Skip requests that are no longer current. */
export function readScreenshotText(png: ArrayBuffer, signal: AbortSignal): Promise<string> {
  const job = queue.then(async () => {
    signal.throwIfAborted()
    const engine = worker ??= new Worker(new URL('./ocr.worker.ts', import.meta.url), { type: 'module' })
    try {
      return await requestOcr(engine, png)
    } catch (error) {
      worker = undefined
      engine.terminate()
      throw error
    }
  })
  queue = job.then(() => {}, () => {})
  return job
}
