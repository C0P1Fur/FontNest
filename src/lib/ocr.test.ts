import { describe, expect, it } from 'vitest'
import { firstOcrLine } from './ocr'

describe('OCR suggestion', () => {
  it('keeps the first line’s text, punctuation, and internal whitespace', () => {
    expect(firstOcrLine('\n  字体 Font  Nest!\r\nsecond line')).toBe('字体 Font  Nest!')
  })

  it('excludes control characters and handles empty results', () => {
    expect(firstOcrLine('A\tB\u0000')).toBe('A B')
    expect(firstOcrLine(' \t\r\n\u0000')).toBe('')
  })

  it('removes OCR word separators between Han characters only', () => {
    expect(firstOcrLine('字体 识别　测试 Font  Nest')).toBe('字体识别测试 Font  Nest')
  })
})
