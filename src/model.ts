export interface Track {
  path: string
  title: string
  artist: string
  album: string
  number: number
  duration: number
  modified?: number
  bitrate: number
  format: string
  cover: string | null
  colors: string[]
}
export interface Folder {
  path: string
  enabled: boolean
}
export interface Library {
  folders: Folder[]
  files: string[]
  tracks: Track[]
  excluded: string[]
  disabledDirs?: string[]
}
export interface StoredLibrary extends Omit<Library, 'folders'> {
  folders: (string | Folder)[]
}
export interface Batch extends Omit<Library, 'excluded' | 'folders'> {
  folders: string[]
  failed: string[]
  missing?: string[]
  warnings: string[]
}
export interface MissingReport {
  folders: string[]
  files: string[]
  tracks: string[]
}
export const sortLabels = {
  title:'歌名', artist:'艺术家', album:'专辑', duration:'时长', quality:'格式 / 码率', modified:'修改时间'
}
export const actions = { toggle:'播放 / 暂停', prev:'上一首', next:'下一首', volUp:'音量 +', volDown:'音量 −', mute:'静音', show:'显示 / 隐藏主窗口' }
export type Action = keyof typeof actions
export type OutputMode = 'shared' | 'exclusive' | 'plugin'
export interface OutputStatus {
  mode: OutputMode
  device: string
  rate: number
  bits: number
  bitPerfect: boolean
  fallbackReason: string
}
const media = ['MediaPlayPause','MediaTrackNext','MediaTrackPrevious','MediaStop']
export function shortcut(e: Pick<KeyboardEvent,'key'|'keyCode'|'ctrlKey'|'shiftKey'|'altKey'|'metaKey'>) {
  const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win'].filter(Boolean)
  const vk = e.keyCode
  const hardware = media.find(k => k === e.key) ?? ({176:media[1],177:media[2],178:media[3],179:media[0]} as Record<number,string>)[vk]
  if (!hardware && (!mods.length || [16,17,18,91,92,93,229].includes(vk) || vk < 8 || vk > 254)) return ''
  const key = hardware ?? (vk === 32 ? 'Space' : ['Left','Up','Right','Down'][vk-37]
    ?? (vk >= 112 && vk <= 135 ? 'F'+(vk-111) : (vk >= 48 && vk <= 57 || vk >= 65 && vk <= 90) ? String.fromCharCode(vk) : 'VK'+vk))
  return [...mods,key].join('+')
}
export function shortcutLabel(combo:string) {
  const aliases:Record<string,string> = {
    MediaPlayPause:'⏯ 播放/暂停',MediaTrackPrevious:'⏮ 上一曲',MediaTrackNext:'⏭ 下一曲',MediaStop:'⏹ 停止',
    VolumeUp:'🔊 音量+',VolumeDown:'🔉 音量−',VolumeMute:'🔇 静音',
    VK175:'🔊 音量+',VK174:'🔉 音量−',VK173:'🔇 静音',
    Space:'空格',Left:'←',Right:'→',Up:'↑',Down:'↓',
    VK8:'Backspace',VK9:'Tab',VK13:'Enter',VK27:'Esc',VK33:'PageUp',VK34:'PageDown',VK35:'End',VK36:'Home',
    VK45:'Insert',VK46:'Delete',VK186:';',VK187:'=',VK188:',',VK189:'−',VK190:'.',VK191:'/',VK192:'`',VK219:'[',VK220:'\\',VK221:']',VK222:"'"}
  return combo.split('+').map(k => aliases[k] ?? k).join(' + ')
}
export interface Session {
  globalHotkeys: boolean
  captureMediaKeys: boolean
  hotkeys: Record<Action,string>
  outputMode: OutputMode
  outputDevice: string
  outputPlugin: string
  sortBy: keyof typeof sortLabels
  sortDir: 'asc' | 'desc'
  favorites: string[]
  mode: 'list' | 'one' | 'shuffle'
  volume: number
  muted: boolean
  last: string | null
  position: number
  pane: boolean
  likedOnly: boolean
  folderView: boolean
  activeFolder: string | null
  light: boolean
  intensity: number
  font: number
  blur: boolean
  lyricBlurRange: number
  bilingual: boolean
  tray: boolean
  toolsDir: string | null
  exportDir: string | null
  aucdEnabled: boolean
}
export const initial: Session = {
  globalHotkeys:true, captureMediaKeys:true,
  hotkeys:{ toggle:'Ctrl+Alt+Space', prev:'Ctrl+Alt+Left', next:'Ctrl+Alt+Right', volUp:'', volDown:'', mute:'', show:'' },
  outputMode:'shared', outputDevice:'', outputPlugin:'',
  sortBy: 'title', sortDir: 'asc',
  favorites: [], mode: 'list', volume: .8, muted: false, last: null,
  position: 0, pane: true, likedOnly: false, folderView: false, activeFolder: null,
  light: false, intensity: 95, font: 32, blur: true, lyricBlurRange: 28, bilingual: true, tray: true,
  toolsDir: null, exportDir: null, aucdEnabled: true
}
export function restoreSession(prefs: Partial<Session> | null): Session {
  return { ...initial, ...prefs, hotkeys:{ ...initial.hotkeys, ...prefs?.hotkeys } }
}
export const empty: Library = { folders: [], files: [], tracks: [], excluded: [] }

const { compare } = new Intl.Collator('zh-CN', { numeric:true, sensitivity:'base' })
export function sortTracks(tracks: Track[], { sortBy, sortDir }: Session) {
  const direction = sortDir === 'asc' ? 1 : -1
  return tracks.sort((a,b) => {
    let order: number
    switch (sortBy) {
      case 'duration': order = a.duration - b.duration; break
      case 'quality': order = compare(a.format,b.format) || a.bitrate - b.bitrate; break
      case 'modified':
        if (a.modified === undefined || b.modified === undefined)
          return Number(a.modified === undefined) - Number(b.modified === undefined) || compare(a.title,b.title)
        order = a.modified - b.modified
        break
      case 'album': order = compare(a.album,b.album) || a.number - b.number; break
      case 'artist': order = compare(a.artist,b.artist); break
      case 'title': return direction * compare(a.title,b.title)
    }
    return direction * order || compare(a.title,b.title)
  })
}

const pathKey = (path: string) => path.replaceAll('\\','/').replace(/\/+$/, '').toLowerCase()
const within = (path: string, folder: string) => path === folder || path.startsWith(folder + '/')

function foldersFrom(entries: StoredLibrary['folders']) {
  const folders = new Map<string, Folder>()
  for (const entry of entries) {
    const folder = typeof entry === 'string' ? { path:entry, enabled:true } : entry
    const key = pathKey(folder.path)
    if (!folders.has(key)) folders.set(key, folder)
  }
  return [...folders.values()]
}

export function restoreLibrary(lib: StoredLibrary): Library {
  return { ...lib, folders: foldersFrom(lib.folders) }
}

// An explicitly imported subfolder controls its own subtree.
export function folderFilter(folders: Folder[], disabledDirs: string[] = []) {
  if (folders.every(f => f.enabled) && !disabledDirs.length) return () => true
  const disabled = new Set(disabledDirs.map(pathKey))
  const roots = folders.map(f => ({ ...f, path:pathKey(f.path) })).sort((a,b) => b.path.length - a.path.length)
  return (path: string) => {
    const key = pathKey(path)
    const matched = roots.find(f => within(key, f.path))
    if (matched) return matched.enabled
    return !disabled.has(pathKey(parentDir(path)))
  }
}

export function scanPaths(lib: Library) {
  return [...lib.folders.filter(f => f.enabled).map(f => f.path), ...lib.files.filter(folderFilter(lib.folders, lib.disabledDirs))]
}

export function fileFolders(lib: Library) {
  const disabled = new Set((lib.disabledDirs ?? []).map(pathKey))
  const groups = new Map<string, { path: string, count: number, enabled: boolean }>()
  for (const file of lib.files) {
    if (lib.folders.some(f => within(pathKey(file), pathKey(f.path)))) continue
    const dir = parentDir(file)
    const key = pathKey(dir)
    const existing = groups.get(key)
    if (existing) existing.count++
    else groups.set(key, { path: dir, count: 1, enabled: !disabled.has(key) })
  }
  return [...groups.values()]
}

export function removeFileDir(lib: Library, dir: string): Library {
  const dirKey = pathKey(dir)
  const inDir = (p: string) => pathKey(parentDir(p)) === dirKey
  const files = lib.files.filter(p => !inDir(p))
  const owned = (p: string) => files.includes(p) || lib.folders.some(f => within(pathKey(p), pathKey(f.path)))
  const disabledDirs = (lib.disabledDirs ?? []).filter(d => pathKey(d) !== dirKey)
  return {
    ...lib, files,
    tracks: lib.tracks.filter(t => owned(t.path)),
    excluded: lib.excluded.filter(owned),
    ...(disabledDirs.length ? { disabledDirs } : { disabledDirs: undefined })
  }
}

export function merge(old: Library, batch: Batch, rescan: boolean, scanned = old.folders): Library {
  const missing = (batch.missing ?? []).map(pathKey)
  const isMissing = (p: string) => missing.some(m => within(pathKey(p), m))
  const folders = foldersFrom([...old.folders, ...batch.folders]).filter(f => !isMissing(f.path))
  const files = [...new Set([...old.files, ...batch.files])].filter(p => !isMissing(p))
  const excluded = old.excluded.filter(path => !batch.files.includes(path) && !isMissing(path))
  const enabled = folderFilter(scanned, old.disabledDirs)
  const failed = batch.failed.map(pathKey)
  const keep = old.tracks.filter(t => !isMissing(t.path) && (!rescan || !enabled(t.path) || failed.some(p => within(pathKey(t.path), p))))
  const tracks = new Map(keep.map(t => [t.path, t]))
  for (const t of batch.tracks) if (!excluded.includes(t.path)) tracks.set(t.path, t)
  const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
  const disabledDirs = (old.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
  return { folders, files, excluded, tracks: Array.from(tracks.values()), ...(disabledDirs.length ? { disabledDirs } : {}) }
}

export function pruneMissing(lib: Library, report: MissingReport): Library {
  if (!report.folders.length && !report.files.length && !report.tracks.length) return lib
  const goneFolders = report.folders.map(pathKey)
  const goneFolderSet = new Set(goneFolders)
  const goneFiles = new Set(report.files.map(pathKey))
  const goneTracks = new Set(report.tracks.map(pathKey))
  const underGoneFolder = (p: string) => goneFolders.some(f => within(pathKey(p), f))
  const folders = lib.folders.filter(f => !goneFolderSet.has(pathKey(f.path)))
  const files = lib.files.filter(p => !goneFiles.has(pathKey(p)) && !underGoneFolder(p))
  const tracks = lib.tracks.filter(t => !goneTracks.has(pathKey(t.path)) && !underGoneFolder(t.path))
  const owned = (p: string) => files.includes(p) || folders.some(f => within(pathKey(p), pathKey(f.path)))
  const excluded = lib.excluded.filter(p => !goneTracks.has(pathKey(p)) && owned(p))
  const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
  const disabledDirs = (lib.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
  if (
    folders.length === lib.folders.length &&
    files.length === lib.files.length &&
    tracks.length === lib.tracks.length &&
    excluded.length === lib.excluded.length &&
    disabledDirs.length === (lib.disabledDirs?.length ?? 0)
  ) return lib
  return { folders, files, tracks, excluded, ...(disabledDirs.length ? { disabledDirs } : {}) }
}

export function removeFolderGroup(lib: Library, dir: string): Library {
  const dirKey = pathKey(dir)
  const inDir = (p: string) => pathKey(parentDir(p)) === dirKey
  const exactFolder = lib.folders.find(f => pathKey(f.path) === dirKey)
  const hasSubdirTracks = lib.tracks.some(t => {
    const pd = pathKey(parentDir(t.path))
    return pd !== dirKey && within(pd, dirKey)
  })
  if (exactFolder && !hasSubdirTracks) {
    const folders = lib.folders.filter(f => pathKey(f.path) !== dirKey)
    const files = lib.files.filter(p => !inDir(p))
    const owned = (p: string) => files.includes(p) || folders.some(f => within(pathKey(p), pathKey(f.path)))
    const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
    const disabledDirs = (lib.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
    return {
      folders, files,
      tracks: lib.tracks.filter(t => owned(t.path)),
      excluded: lib.excluded.filter(owned),
      ...(disabledDirs.length ? { disabledDirs } : {})
    }
  }
  const removed = lib.tracks.filter(t => inDir(t.path))
  const files = lib.files.filter(p => !inDir(p))
  const tracks = lib.tracks.filter(t => !inDir(t.path))
  const extraExcluded = removed
    .filter(t => lib.folders.some(f => within(pathKey(t.path), pathKey(f.path))))
    .map(t => t.path)
  const excluded = [...new Set([...lib.excluded, ...extraExcluded])]
  const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
  const disabledDirs = (lib.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
  return { ...lib, files, tracks, excluded, ...(disabledDirs.length ? { disabledDirs } : {}) }
}

export function mergeFolderRescan(lib: Library, dir: string, batch: Batch, recursive = false): Library {
  const dirKey = pathKey(dir)
  const missing = (batch.missing ?? []).map(pathKey)
  const isMissing = (p: string) => missing.some(m => within(pathKey(p), m))
  const failed = batch.failed.map(pathKey)
  const inScope = (p: string) => recursive ? within(pathKey(p), dirKey) : pathKey(parentDir(p)) === dirKey
  const folders = lib.folders.filter(f => !isMissing(f.path))
  const files = lib.files.filter(p => !isMissing(p))
  const keep = lib.tracks.filter(t => !isMissing(t.path) && (!inScope(t.path) || failed.some(p => within(pathKey(t.path), p))))
  const map = new Map(keep.map(t => [t.path, t]))
  for (const t of batch.tracks) if (!lib.excluded.includes(t.path)) map.set(t.path, t)
  const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
  const disabledDirs = (lib.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
  return { folders, files, excluded: lib.excluded.filter(p => !isMissing(p)), tracks: Array.from(map.values()), ...(disabledDirs.length ? { disabledDirs } : {}) }
}

export function removeFolder(lib: Library, folder: string): Library {
  const folders = lib.folders.filter(f => f.path !== folder)
  const owned = (path: string) => lib.files.includes(path) || folders.some(f => within(pathKey(path), pathKey(f.path)))
  return { ...lib, folders, tracks: lib.tracks.filter(t => owned(t.path)), excluded: lib.excluded.filter(owned) }
}

export function removeTrack(lib: Library, path: string): Library {
  const key = pathKey(path)
  const files = lib.files.filter(p => pathKey(p) !== key)
  const tracks = lib.tracks.filter(t => pathKey(t.path) !== key)
  const underFolder = lib.folders.some(f => within(key, pathKey(f.path)))
  const excluded = underFolder
    ? [...new Set([...lib.excluded, path])]
    : lib.excluded.filter(p => pathKey(p) !== key)
  const activeFileDirs = new Set(files.map(p => pathKey(parentDir(p))))
  const disabledDirs = (lib.disabledDirs ?? []).filter(d => activeFileDirs.has(pathKey(d)))
  return { ...lib, files, tracks, excluded, ...(disabledDirs.length ? { disabledDirs } : { disabledDirs: undefined }) }
}

export function parentDir(path: string): string {
  const normalized = path.replaceAll('/', '\\').replace(/\\+$/, '')
  const idx = normalized.lastIndexOf('\\')
  return idx > 0 ? normalized.slice(0, idx) : normalized
}

export function dirName(dir: string): string {
  const trimmed = dir.replace(/[\\/]+$/, '')
  const idx = Math.max(trimmed.lastIndexOf('\\'), trimmed.lastIndexOf('/'))
  return idx >= 0 ? trimmed.slice(idx + 1) || trimmed : trimmed
}

export function reconcile(session: Session, paths: Set<string>, catalog = paths): Session {
  return {
    ...session, favorites: session.favorites.filter(p => catalog.has(p)),
    last: session.last && paths.has(session.last) ? session.last : null
  }
}

export function adjacent(paths: string[], current: string | null, mode: Session['mode'], direction: number, ended: boolean) {
  if (!paths.length) return
  const index = current ? paths.indexOf(current) : -1
  if (index < 0) return paths[direction > 0 ? 0 : paths.length - 1]
  if (ended && mode === 'one') return paths[index]
  const step = mode === 'shuffle' && paths.length > 1 ? 1 + Math.floor(Math.random() * (paths.length - 1)) : direction
  return paths[(index + step + paths.length) % paths.length]
}

export function edgeDepth(center: number, height: number, percent: number) {
  const edge = Math.min(center, height - center)
  const t = Math.max(0, 1 - Math.max(0, edge) / (height * percent / 100))
  return t * t * (3 - 2 * t)
}

export interface Word { at: number, text: string, end?: number }
export interface Line { at: number, text: string, words: Word[], translation?: string }
const stamp = /(?:\[|<)(\d{1,4}):(\d{1,2})(?:[.:](\d{1,3}))?[>\]]/g
export function parseLyrics(source: string): Line[] {
  const offset = Number(source.match(/\[offset:\s*([+-]?\d+)\]/i)?.[1] ?? 0)
  const timed = new Map<number, Line>()
  const plain: Line[] = []
  const time = (m: RegExpMatchArray) => Math.max(0, Number(m[1])*60000 + Number(m[2])*1000 +
    Number((m[3] ?? '').padEnd(3, '0')) - offset)
  function add(line: Line) {
    if (!line.text.trim()) return
    const first = timed.get(line.at)
    if (!first) timed.set(line.at, line)
    else if (first.text !== line.text) first.translation = line.text
  }
  for (const raw of source.split(/\r?\n|\r/)) {
    const s = raw.trim()
    if (!s || /^\[[a-z]+:.*?\]$/i.test(s)) continue
    const tags = Array.from(s.matchAll(stamp))
    if (!tags.length) { plain.push({ at: -1, text: s, words: [] }); continue }
    const segments = tags.map((tag, i) => ({
      at: time(tag), text: s.slice(tag.index + tag[0].length, tags[i+1]?.index),
      end: tags[i+1] ? time(tags[i+1]) : undefined
    }))
    const words = segments.filter(w => w.text.trim().length)
    if (!words.length) continue
    const text = segments.map(w => w.text).join('').trim()
    if (words.length === 1 && tags.every(t => t[0][0] === '[') && segments.at(-1)?.text) {
      for (const tag of tags) add({ at: time(tag), text, words: [] })
    } else add({ at: time(tags[0]), text, words: segments.filter(w => w.text.length) })
  }
  return timed.size ? [...timed.values()].sort((a,b) => a.at - b.at) : plain
}

export const clock = (ms: number) => {
  const seconds = Math.floor(ms/1000)
  return Math.floor(seconds/60) + ':' + String(seconds%60).padStart(2,'0')
}
