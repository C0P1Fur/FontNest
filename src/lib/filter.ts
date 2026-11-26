import type {
  BrowseContainer,
  Collection,
  Font,
  FontCategory,
  FontQuery,
  LibraryScope,
} from '../types/font'

export const CATEGORY_LABEL: Record<FontCategory, string> = {
  sans: '无衬线',
  serif: '衬线',
  mono: '等宽',
  script: '手写体',
  display: '展示体',
  cjk: '中日韩',
}

export const CATEGORY_ORDER: FontCategory[] = [
  'sans',
  'serif',
  'mono',
  'script',
  'display',
  'cjk',
]

/** 每个分类的兜底栈：字体缺失时至少维持"这是一款衬线/等宽"的观感 */
export const CATEGORY_FALLBACK: Record<FontCategory, string> = {
  sans: "'Segoe UI', system-ui, sans-serif",
  serif: "Georgia, 'Times New Roman', serif",
  mono: "Consolas, 'Courier New', monospace",
  script: "'Segoe Script', cursive",
  display: "Impact, 'Arial Black', sans-serif",
  cjk: "'Microsoft YaHei', 'PingFang SC', sans-serif",
}

export function fontStack(font: Font): string {
  return `'${font.family}', ${CATEGORY_FALLBACK[font.category]}`
}

/** 子序列匹配：`intr` 能命中 `Inter`，用来兜住手快的输入 */
function isSubsequence(needle: string, haystack: string): boolean {
  let i = 0
  for (let j = 0; j < haystack.length && i < needle.length; j += 1) {
    if (haystack[j] === needle[i]) i += 1
  }
  return i === needle.length
}

function matchesScope(font: Font, scope: LibraryScope): boolean {
  switch (scope) {
    case 'enabled':
      return font.enabled
    case 'disabled':
      return !font.enabled
    case 'variable':
      return font.variable
    case 'favorite':
      return font.favorite
    default:
      return true
  }
}

/** 两个容器是否指向同一个浏览目标。用于判断"切换"是否真的发生了 */
export function sameContainer(a: BrowseContainer, b: BrowseContainer): boolean {
  if (a.kind === 'view') return b.kind === 'view' && a.scope === b.scope
  return b.kind === 'collection' && a.id === b.id
}

/**
 * 容器判定：内置视图与分类夹走同一条路径。
 *
 * 这是这次重构的核心 —— 以前视图和分类夹是两层过滤同时生效，
 * 选中"收藏"再点某个分类夹，得到的是交集，左栏两行同时高亮。
 * 现在只有一个容器，两者天然互斥。
 */
export function inContainer(
  font: Font,
  container: BrowseContainer,
  collections: Collection[],
): boolean {
  if (container.kind === 'view') return matchesScope(font, container.scope)

  const collection = collections.find((item) => item.id === container.id)
  // 容器不存在（刚被删）时不能把所有字体都藏起来 —— 当作"全部"处理
  if (!collection) return true
  return collection.fontIds.includes(font.id)
}

/**
 * 取文件名主干：去掉目录，也去掉扩展名。
 *
 * 目录不能进搜索 —— 否则搜 `fonts` 会命中 C:\Windows\Fonts 下全部字体。
 * 扩展名同理：库里每个文件都以 .ttf/.otf 结尾，搜 `ttf` 等于"全选"，
 * 这种词只会稀释真正想找的东西。要按格式筛，那是筛选器该干的事。
 */
function fileStem(path: string): string {
  const cut = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'))
  const name = cut === -1 ? path : path.slice(cut + 1)
  const dot = name.lastIndexOf('.')
  // dot > 0：别把 .fontconfig 这种点开头的整名当扩展名砍掉
  return dot > 0 ? name.slice(0, dot) : name
}

export function applyQuery(fonts: Font[], query: FontQuery): Font[] {
  const needle = query.query.trim().toLowerCase()
  const categories = query.categories

  const filtered = fonts.filter((font) => {
    if (!inContainer(font, query.container, query.collections)) return false
    if (categories.length > 0 && !categories.includes(font.category)) return false
    if (!needle) return true

    const haystack = [
      font.family,
      font.fullName,
      font.psName,
      font.foundry,
      font.designer,
      CATEGORY_LABEL[font.category],
      // 文件名主干：下载来的字体原名五花八门，认文件名比认家族名更快
      fileStem(font.filePath),
    ]
      .join(' ')
      .toLowerCase()

    if (haystack.includes(needle)) return true
    return isSubsequence(needle, font.family.toLowerCase())
  })

  return filtered.sort((a, b) => {
    switch (query.sort) {
      case 'styles':
        return b.instanceCount - a.instanceCount || a.family.localeCompare(b.family)
      case 'year':
        return a.year - b.year || a.family.localeCompare(b.family)
      case 'state':
        return Number(b.enabled) - Number(a.enabled) || a.family.localeCompare(b.family)
      default:
        return a.family.localeCompare(b.family, 'en')
    }
  })
}

export interface LibraryCounts {
  all: number
  enabled: number
  disabled: number
  variable: number
  favorite: number
  categories: Record<FontCategory, number>
}

/**
 * 字体族数量：同一 family 的 Regular/Bold/Italic 算一款。
 *
 * 界面上的"我有多少个字体"说的都是这个数 —— 用户装的是字族，
 * 数到字重（442 个）对比他心里的"几百款字体"没有意义。
 */
export function countFamilies(fonts: Font[]): number {
  const families = new Set<string>()
  for (const font of fonts) families.add(font.family.toLowerCase())
  return families.size
}

/**
 * 侧栏各项计数，**全部以字体族为单位**。
 *
 * 一个族可能只装了部分字重（比如只装了 Regular）。这类族的归属规则是：
 * 只要**有一个**字重装上了就算「已安装」，否则算「未安装」——这样
 * `enabled + disabled` 恒等于 `all`，不会出现"装了一部分，两边都数它"。
 */
export function countLibrary(fonts: Font[]): LibraryCounts {
  const categories: Record<FontCategory, number> = {
    sans: 0,
    serif: 0,
    mono: 0,
    script: 0,
    display: 0,
    cjk: 0,
  }

  // key 是小写族名；值记录这一族聚合后的状态
  const families = new Map<
    string,
    { enabled: boolean; variable: boolean; favorite: boolean }
  >()

  for (const font of fonts) {
    const key = font.family.toLowerCase()
    const seen = families.get(key)
    if (seen) {
      seen.enabled ||= font.enabled
      seen.variable ||= font.variable
      seen.favorite ||= font.favorite
      continue
    }
    families.set(key, {
      enabled: font.enabled,
      variable: font.variable,
      favorite: font.favorite,
    })
    // 分类按族里遇到的第一个字重定 —— 同族字重的分类总是一致的，
    // 用它而不是"每个分类各数一遍"，分类计数之和才等于 all
    categories[font.category] += 1
  }

  let enabled = 0
  let variable = 0
  let favorite = 0
  for (const family of families.values()) {
    if (family.enabled) enabled += 1
    if (family.variable) variable += 1
    if (family.favorite) favorite += 1
  }

  return {
    all: families.size,
    enabled,
    disabled: families.size - enabled,
    variable,
    favorite,
    categories,
  }
}
