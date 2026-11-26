/**
 * 复制文本到剪贴板。
 *
 * 优先用 async clipboard API：Tauri 的 WebView 跑在 `*.localhost` 上，
 * 按 Chromium 的规则属于安全上下文，这个 API 是可用的。
 *
 * 但它仍可能被拒（权限、自动化环境、某些 Linux WebKit），所以留一条
 * textarea + execCommand 的老路。两条都不行就返回 false —— 让调用方
 * 明确告诉用户"没复制成功"，静默失败比报错更让人困惑。
 */
export async function copyText(text: string): Promise<boolean> {
  const clipboard = (
    globalThis as {
      navigator?: { clipboard?: { writeText?: (value: string) => Promise<void> } }
    }
  ).navigator?.clipboard

  if (clipboard?.writeText) {
    try {
      await clipboard.writeText(text)
      return true
    } catch {
      // 权限被拒时继续走兜底，别在这里就判死刑
    }
  }

  return copyWithTextarea(text)
}

function copyWithTextarea(text: string): boolean {
  if (typeof document === 'undefined') return false

  try {
    const area = document.createElement('textarea')
    area.value = text
    area.setAttribute('readonly', '')
    // 放在视口外：不能让用户看到一闪而过的选中效果
    area.style.position = 'fixed'
    area.style.top = '-1000px'
    area.style.opacity = '0'
    document.body.appendChild(area)
    area.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(area)
    return ok
  } catch {
    return false
  }
}
