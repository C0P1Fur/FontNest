import { describe, expect, it } from 'vitest'
import { decodeCtc, REC_HEIGHT, recInput } from './ocr-rec'

describe('PP-OCRv5 Mobile REC', () => {
  it('packs normalized BGR planes with zero padding', () => {
    const rgba = new Uint8ClampedArray(REC_HEIGHT * 4)
    rgba.set([255, 128, 0, 255])
    const { tensor, inputWidth } = recInput(rgba, 1)
    const plane = REC_HEIGHT * inputWidth

    expect(inputWidth).toBe(320)
    expect(tensor[0]).toBe(-1)
    expect(tensor[plane]).toBeCloseTo(128 / 127.5 - 1)
    expect(tensor[2 * plane]).toBe(1)
    expect(tensor[1]).toBe(0)
    expect(recInput(new Uint8ClampedArray(REC_HEIGHT * 321 * 4), 321).inputWidth).toBe(328)
  })

  it('drops blank and repeated classes while preserving separated repeats and spaces', () => {
    const labels = [1, 1, 0, 1, 3, 2, 2, 0]
    const scores = new Float32Array(labels.length * 4)
    labels.forEach((label, step) => { scores[step * 4 + label] = 1 })

    expect(decodeCtc(scores, [1, labels.length, 4], ['字', 'A'])).toBe('字字 A')
  })

  it('rejects output with the wrong number of dictionary classes', () => {
    expect(() => decodeCtc(new Float32Array(2), [1, 1, 2], ['字'])).toThrow('字符表不匹配')
  })
})
