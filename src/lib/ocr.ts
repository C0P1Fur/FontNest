import { createWorker, OEM, PSM } from 'tesseract.js'
import type { Worker } from 'tesseract.js'

let worker: Worker | undefined
let queue = Promise.resolve()

async function withTimeout<T>(operation: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error('OCR 超时')), 30_000)
  })
  try {
    return await Promise.race([operation, timeout])
  } finally {
    clearTimeout(timer)
  }
}

async function openWorker(): Promise<Worker> {
  const assets = new URL('ocr/', document.baseURI).href
  let rejectInitialization!: (reason: unknown) => void
  const initializationError = new Promise<never>((_, reject) => {
    rejectInitialization = reject
  })
  const creation = createWorker(['eng', 'chi_sim'], OEM.LSTM_ONLY, {
    workerPath: assets + 'worker.min.js',
    corePath: assets,
    langPath: assets,
    cacheMethod: 'none',
    workerBlobURL: false,
    errorHandler: rejectInitialization,
  })
  let engine: Worker | undefined
  try {
    engine = await withTimeout(Promise.race([creation, initializationError]))
    await withTimeout(engine.setParameters({ tessedit_pageseg_mode: PSM.SINGLE_LINE }))
    return engine
  } catch (error) {
    if (engine) await engine.terminate()
    else void creation.then((late) => late.terminate(), () => {})
    throw error
  }
}

export function firstOcrLine(text: string): string {
  const line = text.split(/\r\n|[\r\n\u2028\u2029]/)
    .map((line) => line.replaceAll('\t', ' ').replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\x7F-\x9F]/g, '').trim())
    .find(Boolean) ?? ''
  // Tesseract inserts word separators within lines of Chinese text.
  return line.replace(/(\p{Script=Han})[ \u3000]+(?=\p{Script=Han})/gu, '$1')
}

/** One worker processes one image at a time. Obsolete queued images are skipped. */
export function readScreenshotText(png: ArrayBuffer, signal: AbortSignal): Promise<string> {
  const job = queue.then(async () => {
    signal.throwIfAborted()
    worker ??= await openWorker()
    signal.throwIfAborted()
    try {
      const { data } = await withTimeout(worker.recognize(new Blob([png], { type: 'image/png' })))
      return firstOcrLine(data.text)
    } catch (error) {
      const failed = worker
      worker = undefined
      await failed.terminate()
      throw error
    }
  })
  queue = job.then(() => {}, () => {})
  return job
}
