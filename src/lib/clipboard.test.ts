import { afterEach, describe, expect, it, vi } from 'vitest'
import { copyText } from './clipboard'

/**
 * 复制这条链路失败时用户**看不出**区别（点了没反应），
 * 所以三条分支都要有测试盯着。
 */

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('copyText', () => {
  it('优先走 async clipboard API', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })

    await expect(copyText('Inter')).resolves.toBe(true)
    expect(writeText).toHaveBeenCalledWith('Inter')
  })

  it('API 被拒时返回 false，而不是抛错', async () => {
    const writeText = vi.fn().mockRejectedValue(new Error('denied'))
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    // node 环境没有 document，兜底路径也走不通
    await expect(copyText('Inter')).resolves.toBe(false)
  })

  it('没有 clipboard API 时不会崩', async () => {
    vi.stubGlobal('navigator', {})
    await expect(copyText('Inter')).resolves.toBe(false)
  })

  it('navigator 整个缺失（老环境）也不会崩', async () => {
    vi.stubGlobal('navigator', undefined)
    await expect(copyText('Inter')).resolves.toBe(false)
  })
})
