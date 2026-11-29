import { describe, expect, it } from 'vitest'
import { isReportStale } from './recognizeImage'

/**
 * 结果作废的判据。
 *
 * 候选是拿"某段文字"渲染后跟截图比的：文字一改，字形、字宽、字距全变，
 * 旧候选和叠图都不再成立。之前这里没做检查，改了原文还能看到旧结果。
 */
describe('isReportStale', () => {
  it('没有结果时不算过期', () => {
    expect(isReportStale(null, 'Rag 8g')).toBe(false)
  })

  it('文字没变不算过期', () => {
    expect(isReportStale('Rag 8g', 'Rag 8g')).toBe(false)
  })

  it('只加了首尾空白不算过期', () => {
    expect(isReportStale('Rag 8g', '  Rag 8g  ')).toBe(false)
  })

  it('文字变了就算过期', () => {
    expect(isReportStale('Rag 8g', 'Rag 9g')).toBe(true)
    expect(isReportStale('Rag 8g', '')).toBe(true)
  })
})
