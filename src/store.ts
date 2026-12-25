import { useSyncExternalStore } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { restoreSession, type Action, type MissingReport, type OutputStatus, adjacent, empty, folderFilter, initial, merge, mergeFolderRescan, parentDir, pruneMissing, reconcile, removeFileDir, removeFolder, removeFolderGroup, removeTrack as dropTrack, restoreLibrary, scanPaths, sortTracks,
  type Batch, type Library, type Session, type StoredLibrary, type Track } from './model'

function atom<T>(value: T) {
  const listeners = new Set<() => void>()
  const get = () => value
  const subscribe = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn) } }
  return { get, use: () => useSyncExternalStore(subscribe, get),
    useSelected: <R>(select: (x:T) => R) => useSyncExternalStore(subscribe, () => select(value)),
    set(next: T) { value = next; listeners.forEach(fn => fn()) } }
}
export const win = getCurrentWindow()
export const session = atom(initial)
type Registrations = Partial<Record<Action|'media',{ok:boolean,message:string}>>
export const hotkeyStatus = atom<Registrations>({})
export const recording = atom<Action|null>(null)
export const outputStatus = atom<OutputStatus|null>(null)

function configureKeys() {
  const {globalHotkeys,captureMediaKeys,hotkeys} = session.get()
  const config = {globalHotkeys,captureMediaKeys,hotkeys,recording:!!recording.get()}
  return invoke<Registrations>('configure_hotkeys',{config}).then(hotkeyStatus.set).catch(notify)
}
export function record(action:Action|null) {
  if (recording.get() === action) return
  recording.set(action)
  void configureKeys()
}
export function bindKey(action:Action,key:string) {
  recording.set(null)
  patch({hotkeys:{...session.get().hotkeys,[action]:key}})
}
function configureOutput() {
  const {outputMode:mode,outputDevice:device,outputPlugin:plugin} = session.get()
  return control('SetOutput',{mode,device,plugin})
}
export const library = atom(empty)
export const playing = atom(false)
export const position = atom(0)
export const message = atom('')
export const scanning = atom<number | null>(null)
export const dragging = atom(false)
export const pane = {
  get: () => session.get().pane,
  use: () => session.useSelected(s => s.pane),
  set: (pane: boolean) => patch({ pane })
}
export const lyricRevision = atom(0)
let savingTrack = false
let guardQuit: ((quit: () => void) => void) | undefined
export function onQuit(guard?: typeof guardQuit) { guardQuit = guard }
let timer: number
export function notify(value: unknown) {
  message.set(String(value))
  clearTimeout(timer)
  timer = window.setTimeout(() => message.set(''), 4600)
}

// Keep disabled metadata on disk and out of the published library and transport.
let catalog = empty
let tracks = new Map<string, Track>()
let loaded: string | null = null
let queue: string[] = []
let upcoming: string[] = []
let history: string[] = []
let writes = Promise.resolve()
let dirty = false
let saveTimer: number
let initialized = false
let quitting = false
let lastCheckpoint = 0
function bounded(path: string, ms: number) {
  return Number.isFinite(ms) ? Math.max(0, Math.min(Math.round(ms), tracks.get(path)!.duration)) : 0
}
function persist(data: Session | Library, failed:(e:unknown)=>void = e => notify('保存失败 · ' + e)) {
  if (quitting && !('tracks' in data)) return writes
  writes = writes.then(() => invoke<void>('save', { library: 'tracks' in data, data }))
    .catch(failed)
  return writes
}
function flush() {
  if (dirty) { dirty = false; persist({ ...session.get(), position: position.get() }) }
  return writes
}
async function quit() {
  if (quitting) return
  quitting = true
  clearTimeout(saveTimer)
  try {
    if (initialized) {
      // The audio thread processes this after any queued seek or track change.
      const final = await invoke<[string, number] | null>('pause_snapshot')
      await writes
      if (final && tracks.has(final[0])) {
        position.set(bounded(final[0], final[1]))
        session.set({ ...session.get(), last: final[0], position: position.get() })
      }
      await invoke('save', { library:false, data:{ ...session.get(), position:position.get() } })
    }
    await invoke('quit')
  } catch (e) {
    quitting = false
    // Tray Quit can fail while the window is hidden.
    await invoke('ready').catch(notify)
    notify('退出失败 · ' + e)
  }
}
const immediateKeys: (keyof Session)[] = [
  'outputMode', 'outputDevice', 'outputPlugin', 'toolsDir', 'exportDir',
  'tray', 'aucdEnabled', 'globalHotkeys', 'captureMediaKeys', 'hotkeys', 'light', 'blur', 'bilingual'
]
export function patch(fields: Partial<Session>) {
  session.set({ ...session.get(), ...fields })
  if ('globalHotkeys' in fields || 'captureMediaKeys' in fields || fields.hotkeys) void configureKeys()
  if ('outputMode' in fields || 'outputDevice' in fields || 'outputPlugin' in fields) void configureOutput()
  if (fields.sortBy || fields.sortDir) {
    const lib = library.get()
    library.set({ ...lib, tracks:sortTracks([...lib.tracks], session.get()) })
  }
  if (fields.sortBy === 'modified') void loadModified().catch(notify)
  dirty = true
  clearTimeout(saveTimer)
  if (immediateKeys.some(k => k in fields)) void flush()
  else saveTimer = window.setTimeout(flush, 180)
}

function control(type: string, value?: unknown) {
  return invoke<void>('control', { command: value === undefined ? { type } : { type, value } }).catch(notify)
}
export function volume(level: number) {
  patch({ volume: level })
  void control('SetVolume', level)
  if (session.get().muted) mute()
}
export function mute() {
  const muted = !session.get().muted
  patch({ muted })
  void control('SetMuted', muted)
}

async function loadModified() {
  const paths = catalog.tracks.filter(t => t.modified === undefined).map(t => t.path)
  if (!paths.length) return
  const [times,warnings] = await invoke<[Record<string,number>,string[]]>('modification_times', { paths })
  if (warnings.length) notify(warnings[0])
  if (Object.keys(times).length) updateLibrary({ ...catalog, tracks:catalog.tracks.map(t =>
    t.modified === undefined && times[t.path] !== undefined ? { ...t, modified:times[t.path] } : t) })
}

function updateLibrary(lib: Library, save = true) {
  catalog = lib
  const enabled = folderFilter(lib.folders, lib.disabledDirs)
  const active = lib.tracks.filter(t => enabled(t.path))
  sortTracks(active, session.get())
  tracks = new Map(active.map(t => [t.path, t]))
  const paths = new Set(tracks.keys())
  if (loaded && !paths.has(loaded)) {
    loaded = null
    playing.set(false)
    position.set(0)
    void control('Stop')
  }
  queue = queue.filter(p => paths.has(p))
  upcoming = upcoming.filter(p => paths.has(p))
  history = history.filter(p => paths.has(p))
  library.set({ ...lib, tracks:active })
  const next = reconcile(session.get(), paths, new Set(lib.tracks.map(t => t.path)))
  next.position = next.last ? bounded(next.last, initialized ? position.get() : next.position) : 0
  position.set(next.position)
  next.last ??= active[0]?.path ?? null
  session.set(next)
  if (save) { persist(lib); persist(next) }
}
export function removeRoot(folder: string) { updateLibrary(removeFolder(catalog, folder)) }
export function removeTrack(path: string) {
  updateLibrary(dropTrack(catalog, path))
  notify('已从列表移除')
}
export function removeFolderView(dir: string) {
  updateLibrary(removeFolderGroup(catalog, dir))
  notify('已从列表移除')
}
let pruning = false
let lastPrune = 0
export async function pruneLibrary(force = false): Promise<number> {
  if (pruning || savingTrack || scanning.get() !== null) return 0
  if (!catalog.folders.length && !catalog.files.length && !catalog.tracks.length) return 0
  const now = performance.now()
  if (!force && now - lastPrune < 1500) return 0
  pruning = true
  lastPrune = now
  try {
    const snapshot = catalog
    const report = await invoke<MissingReport | undefined>('prune_missing', {
      folders: snapshot.folders.map(f => f.path),
      files: snapshot.files,
      tracks: snapshot.tracks.map(t => t.path)
    })
    if (!report) return 0
    const next = pruneMissing(catalog, report)
    if (next === catalog) return 0
    const removed = catalog.tracks.length - next.tracks.length
    updateLibrary(next)
    return Math.max(removed, (catalog.folders.length - next.folders.length) + (catalog.files.length - next.files.length) > 0 ? 1 : 0)
  } catch {
    return 0
  } finally {
    pruning = false
  }
}
export async function refreshLibrary() {
  if (savingTrack) { notify('正在保存歌曲，请稍后再试'); return }
  if (scanning.get() !== null) { notify('正在扫描，请稍后再试'); return }
  const removed = await pruneLibrary(true)
  const roots = scanPaths(catalog)
  if (!roots.length) {
    notify(removed > 0 ? '已刷新资料库 · 清理已删除项目' : '请先在设置中启用音乐文件夹')
    return
  }
  await scan()
}
export async function rescanFolder(dir: string) {
  if (savingTrack) { notify('正在保存歌曲，请稍后再试'); return }
  if (scanning.get() !== null) { notify('正在扫描，请稍后再试'); return }
  await pruneLibrary(true)
  const dirKey = dir.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase()
  const underRoot = catalog.folders.some(f => {
    const fk = f.path.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase()
    return f.enabled && (dirKey === fk || dirKey.startsWith(fk + '/'))
  })
  const dirFiles = catalog.files.filter(p => parentDir(p).replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase() === dirKey)
  const targets = underRoot ? [dir] : dirFiles
  if (!targets.length) {
    notify('该文件夹已不存在，已从列表移除')
    return
  }
  scanning.set(0)
  try {
    const disabled = catalog.folders.filter(f => !f.enabled).map(f => f.path)
    const batch = await invoke<Batch>('scan', { paths: targets, disabled })
    updateLibrary(mergeFolderRescan(catalog, dir, batch, underRoot))
    const suffix = batch.warnings.length ? ' · ' + batch.warnings.length + ' 个问题，' + batch.warnings[0] : ''
    notify((batch.tracks.length ? '已刷新 · ' + batch.tracks.length + ' 首歌曲' : '该文件夹已无音频文件') + suffix)
  } catch (e) { notify(e) } finally { scanning.set(null) }
}
export async function saveTrack(path: string, draft: unknown) {
  if (scanning.get() !== null) throw new Error('正在扫描，请稍后保存')
  savingTrack = true
  try {
    const {track,warnings} = await invoke<{track:Track | null, warnings:string[]}>('save_details',{path,draft})
    lyricRevision.set(lyricRevision.get()+1)
    if (!track) return warnings
    updateLibrary({ ...catalog,tracks:catalog.tracks.map(t => t.path===path ? track : t) },false)
    await persist(catalog,e => { warnings.push('音频已保存，资料库保存失败 · '+e) })
    return warnings
  } finally { savingTrack = false }
}
export function setFolderEnabled(path: string, enabled: boolean) {
  updateLibrary({ ...catalog, folders: catalog.folders.map(f => f.path === path ? { ...f, enabled } : f) })
}
export function setFileDirEnabled(dir: string, enabled: boolean) {
  const key = dir.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase()
  const rest = (catalog.disabledDirs ?? []).filter(d => d.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase() !== key)
  const disabledDirs = enabled ? rest : [...rest, dir]
  updateLibrary({ ...catalog, ...(disabledDirs.length ? { disabledDirs } : { disabledDirs: undefined }) })
}
export function removeFileFolder(dir: string) {
  updateLibrary(removeFileDir(catalog, dir))
}
export async function openExternal(paths: string[]) {
  if (!paths.length) return
  const norm = (p: string) => p.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase()
  const firstKey = norm(paths[0])
  if (paths.length === 1) {
    const existing = [...tracks.values()].find(t => norm(t.path) === firstKey)
    if (existing) {
      play(existing.path, library.get().tracks)
      notify('正在播放 · ' + existing.title)
      return
    }
  }
  // Re-enable disabled folders/file-dirs if the user explicitly opened or dropped a path from them.
  const openedKeys = paths.map(norm)
  const openedDirs = new Set(paths.map(p => norm(parentDir(p))))
  const within = (p: string, dir: string) => p === dir || p.startsWith(dir + '/')
  const needEnableFolder = catalog.folders.some(f => !f.enabled && openedKeys.some(k => within(k, norm(f.path))))
  const needEnableFileDir = catalog.disabledDirs?.some(d => openedDirs.has(norm(d))) ?? false
  if (needEnableFolder || needEnableFileDir) {
    const folders = needEnableFolder
      ? catalog.folders.map(f => !f.enabled && openedKeys.some(k => within(k, norm(f.path))) ? { ...f, enabled: true } : f)
      : catalog.folders
    const rest = (catalog.disabledDirs ?? []).filter(d => !openedDirs.has(norm(d)))
    updateLibrary({ ...catalog, folders, ...(rest.length ? { disabledDirs: rest } : { disabledDirs: undefined }) })
  }
  await scan(paths, true)
}
export async function scan(paths?: string[], autoPlay = false) {
  if (savingTrack) { notify('正在保存歌曲，请稍后再试'); return }
  if (scanning.get() !== null) { notify('正在扫描，请稍后再试'); return }
  const { folders, disabledDirs } = catalog
  const roots = paths ? (autoPlay ? paths : paths.filter(folderFilter(folders, disabledDirs))) : scanPaths(catalog)
  if (!roots.length) { notify('请先在设置中启用音乐文件夹'); return }
  scanning.set(0)
  try {
    const disabled = folders.filter(f => !f.enabled).map(f => f.path)
    const batch = await invoke<Batch>('scan', { paths:roots, disabled })
    const norm = (p: string) => p.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase()
    const trackKeys = new Set(batch.tracks.map(t => norm(t.path)))
    const failedKeys = new Set(batch.failed.map(norm))
    batch.files = batch.files.filter(path => trackKeys.has(norm(path)) || failedKeys.has(norm(path)))
    updateLibrary(merge(catalog, batch, !paths, folders))
    if (paths) pane.set(true)
    const fileKeys = new Set(batch.files.map(norm))
    const dropped = autoPlay
      ? (batch.tracks.find(t => fileKeys.has(norm(t.path))) ?? batch.tracks[0])
      : undefined
    if (dropped) {
      if (session.get().likedOnly || session.get().folderView) patch({ likedOnly: false, folderView: false, activeFolder: null })
      play(dropped.path, library.get().tracks)
    }
    const suffix = batch.warnings.length ? ' · ' + batch.warnings.length + ' 个问题，' + batch.warnings[0] : ''
    if (!batch.tracks.length && paths && !batch.warnings.length) {
      notify('未找到可播放的音频文件')
    } else if (dropped) {
      notify((batch.tracks.length === 1 ? '正在播放 · ' : '读取 ' + batch.tracks.length + ' 首歌曲 · 正在播放 ') + dropped.title + suffix)
    } else {
      notify('读取 ' + batch.tracks.length + ' 首歌曲' + suffix)
    }
    if (batch.warnings.length) console.warn(batch.warnings)
  } catch (e) { notify(e) } finally { scanning.set(null) }
}
export async function pick() {
  const folder = await invoke<string | null>('pick_folder').catch(notify)
  if (folder) await scan([folder])
}

export function play(path: string, list?: Track[], at = 0, paused = false) {
  const track = tracks.get(path)
  if (!track) return
  if (list) { queue = list.map(t => t.path); upcoming = []; history = [] }
  void control('PlayTrack', { track, at, paused })
}
export function enqueue(path: string) {
  upcoming = [path, ...upcoming.filter(p => p !== path)]
  notify('已设为下一首')
}
export function seek(value: number) {
  const path = session.get().last
  if (!path) return
  const duration = tracks.get(path)!.duration
  const ms = Math.min(bounded(path, value), Math.max(0, duration - 1))
  if (loaded === path) void control('Seek', ms)
  else play(path, undefined, ms, true)
}
function advance(direction: number, ended = false) {
  const { last, mode } = session.get()
  const paths = queue.length ? queue : library.get().tracks.map(t => t.path)
  const chosen = direction > 0 ? upcoming.shift() : history.pop()
  const next = chosen ?? adjacent(paths, last, mode, direction, ended)
  if (direction > 0 && last && last !== next) {
    history.push(last)
    if (history.length > 500) history.shift()
  }
  if (next) play(next)
}
export function transport(action: string) {
  switch (action) {
    case 'toggle':
    case 'resume':
      if (loaded) void control(action === 'toggle' ? 'TogglePlay' : 'Resume')
      else if (session.get().last) play(session.get().last!, undefined, position.get())
      else { pane.set(true); notify('请先添加音乐') }
      break
    case 'mute': mute(); break
    case 'volUp': volume(Math.min(1,session.get().volume+.05)); break
    case 'volDown': volume(Math.max(0,session.get().volume-.05)); break
    case 'pause': void control('Pause'); break
    case 'stop': checkpoint(null, 0); void control('Stop'); break
    case 'next': advance(1); break
    case 'prev': advance(-1); break
    case 'quit': {
      if (guardQuit) guardQuit(quit)
      else void quit()
      break
    }
  }
}
export function favorite(path: string) {
  const { favorites } = session.get()
  patch({ favorites: favorites.includes(path) ? favorites.filter(p => p !== path) : [path, ...favorites] })
}

function checkpoint(path: string | null, ms: number) {
  position.set(ms)
  lastCheckpoint = performance.now()
  session.set({ ...session.get(), last:path ?? session.get().last, position:ms })
  dirty = true
  void flush()
}
interface Playback { path: string | null, playing: boolean, position: number, ended: boolean, seeked: boolean }
function sync(p: Playback) {
  if (p.path && !tracks.has(p.path)) { void control('Stop'); return }
  const changed = loaded !== p.path || playing.get() !== p.playing
  loaded = p.ended ? null : p.path
  if (playing.get() !== p.playing) playing.set(p.playing)
  // Volume and mute commands also emit idle events before the first Play.
  if (!p.path) return
  const ms = p.ended ? 0 : bounded(p.path, p.position)
  if (changed || p.seeked || p.ended || performance.now() - lastCheckpoint >= 2000)
    checkpoint(p.path, ms)
  else position.set(ms)
  if (p.ended && !quitting) advance(1, true)
}

export async function boot() {
  const [lib, prefs] = await Promise.all([
    invoke<StoredLibrary | null>('load', { library: true }), invoke<Partial<Session> | null>('load', { library: false })
  ])
  session.set(restoreSession(prefs))
  updateLibrary(restoreLibrary(lib ?? empty), false)
  if (session.get().sortBy === 'modified') void loadModified().catch(notify)
  session.set({ ...session.get(), pane:prefs?.pane ?? !session.get().last })
  await Promise.all([
    listen<OutputStatus>('output-status', e => outputStatus.set(e.payload)),
    listen<string>('recorded-key', e => {
      const action = recording.get()
      if (action) bindKey(action,e.payload)
    }),
    listen<Playback>('playback', e => sync(e.payload)),
    listen<string>('failure', e => notify('播放失败 · ' + e.payload)),
    listen<string>('transport', e => transport(e.payload)),
    listen<number>('seek', e => seek(e.payload)),
    listen<number>('scanning', e => scanning.set(e.payload)),
    listen<string[]>('open-files', e => { if (e.payload.length) void openExternal(e.payload) }),
    listen('restore', () => document.getElementById('stage')?.animate([
      { transform: 'translateY(12px) scale(.978)', opacity: .25 },
      { transform: 'translateY(0) scale(1)', opacity: 1 }
    ], { duration: 430, easing: 'cubic-bezier(.17,.86,.24,1)' })),
    getCurrentWebview().onDragDropEvent(({ payload }) => {
      dragging.set(payload.type === 'enter' || payload.type === 'over')
      if (payload.type === 'drop') void openExternal(payload.paths)
    }),
    win.onCloseRequested(e => {
      e.preventDefault()
      if (session.get().tray) {
        checkpoint(null, position.get())
        void win.hide().catch(notify)
      } else transport('quit')
    })
  ])
  await control('SetVolume', session.get().volume)
  await control('SetMuted', session.get().muted)
  await Promise.all([configureOutput(),configureKeys()])
  initialized = true
  const pending = await invoke<string[] | undefined>('take_pending_open').catch(() => undefined)
  if (pending?.length) void openExternal(pending).finally(() => void pruneLibrary(true))
  else void pruneLibrary(true)
  window.addEventListener?.('focus', () => { void pruneLibrary() })
}
