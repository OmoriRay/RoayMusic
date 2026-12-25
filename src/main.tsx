import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { actions, fileFolders, initial, shortcut, shortcutLabel, type Action, type OutputMode, type OutputStatus, scanPaths, type Track } from './model'
import { Player, Lyrics } from './Player'
import { Library } from './Library'
import { Tool, Icon, Modal } from './ui'
import { record, recording, hotkeyStatus, bindKey, outputStatus, boot, message, library, win, session, patch, pick, refreshLibrary, removeFileFolder, removeRoot, setFileDirEnabled, setFolderEnabled, notify, pane, dragging, scanning, transport, mute, volume } from './store'
import './style.css'

interface ToolInfo { exe:string, installed:boolean }
interface CacheStats { bytes:number, files:number }

function AnalysisSettings({customDir,children}:{customDir:string|null,children:ReactNode}) {
  const [tool,setTool] = useState<ToolInfo>()
  const [stats,setStats] = useState<CacheStats>()
  const [clearing,setClearing] = useState(false)
  const [error,setError] = useState('')
  const [cacheError,setCacheError] = useState('')
  useEffect(() => {
    let live = true
    setTool(undefined)
    setError('')
    const refresh = () => {
      invoke<ToolInfo>('inspect_tools',{customDir}).then(info => {
        if (live) { setTool(info); setError('') }
      }).catch(e => { if (live) setError(String(e)) })
    }
    refresh()
    window.addEventListener('focus',refresh)
    return () => { live=false; window.removeEventListener('focus',refresh) }
  },[customDir])
  async function refreshStats() {
    try {
      setStats(await invoke<CacheStats>('analysis_cache_stats'))
      setCacheError('')
    } catch (e) { setCacheError(String(e)) }
  }
  useEffect(() => { void refreshStats() },[])
  async function change() {
    const dir = await invoke<string|null>('pick_folder',{tools:true})
    if (dir) patch({toolsDir:dir})
  }
  async function clear() {
    setClearing(true)
    try {
      await invoke('clear_analysis_cache')
      await refreshStats()
    } finally { setClearing(false) }
  }
  return <>
    <div className="tool-location" role="status">
      {error || (tool ? <>
        <strong>{tool.installed ? '已检测到 auCDtect.exe' : '将 auCDtect.exe 放入工具目录后即可使用'}</strong>
        <p>{tool.exe}</p>
      </> : '正在检查工具目录…')}
    </div>
    <div className="setting tool-actions">
      <button className="text-action" onClick={() => invoke('open_tools_dir',{customDir}).catch(notify)}>
        <Icon name="folder" size={16}/>打开工具目录</button>
      <button className="text-action" onClick={() => change().catch(notify)}>更改目录</button>
      {customDir && <button className="text-action" onClick={() => patch({toolsDir:null})}>恢复默认</button>}
    </div>
    {children}
    <div className="setting">
      <span>分析缓存<small>{cacheError || (stats ? (stats.bytes/1048576).toFixed(2)+' MB · '+stats.files+' 个文件' : '读取中…')}</small></span>
      <button className="text-action" disabled={clearing || !stats?.files} onClick={() => clear().catch(notify)}>
        {clearing?'清理中…':'清理分析缓存'}</button>
    </div>
  </>
}

interface Choice { id:string, name:string, isDefault?:boolean, error?:string }
function Picker({items,value,label,loading,choose}:{items:Choice[],value:string,label:string,loading?:boolean,choose:(id:string)=>void}) {
  const [open,setOpen] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const selected = items.find(i => i.id===value)?.name ?? (loading ? '加载中…' : '所选项不可用')
  useEffect(() => {
    if (!open) return
    const dismiss = (e: PointerEvent) => {
      if (e.target instanceof Node && root.current?.contains(e.target)) return
      setOpen(false)
    }
    window.addEventListener('pointerdown', dismiss, true)
    return () => window.removeEventListener('pointerdown', dismiss, true)
  }, [open])
  return <div ref={root} className="output-picker" onKeyDown={e => {
    if (e.key==='Escape' && open) { e.preventDefault(); setOpen(false) }
  }}>
    <button className="keycap" aria-label={label+' · '+selected} aria-expanded={open} onClick={() => setOpen(!open)}>
      <span>{selected}</span><Icon name="arrow" size={13}/></button>
    {open && <div className="context glass output-menu">
      {items.map(i => <button key={i.id} aria-pressed={value===i.id} disabled={!!i.error} title={i.error || i.name}
        onClick={() => { choose(i.id); setOpen(false) }}>
        <span>{i.name}{i.isDefault && ' · 默认'}{i.error && ' · 不兼容'}</span>
      </button>)}
    </div>}
  </div>
}
const modes = {shared:'共享',exclusive:'WASAPI 独占',plugin:'输出插件'}
function OutputSettings() {
  const s = session.use()
  const live = outputStatus.use()
  const plugin = s.outputMode==='plugin'
  const [devices,setDevices] = useState<Choice[]>([])
  const [plugins,setPlugins] = useState<Choice[]>([])
  const [devicesReady,setDevicesReady] = useState(false)
  const [pluginsReady,setPluginsReady] = useState(false)
  function refresh() {
    void invoke<Choice[]>('output_devices').then(list => { setDevices(list); setDevicesReady(true) }).catch(notify)
    if (plugin) void invoke<Choice[]>('output_plugins').then(list => { setPlugins(list); setPluginsReady(true) }).catch(notify)
  }
  useEffect(refresh,[plugin])
  useEffect(() => {
    const before = outputStatus.get()
    void invoke<OutputStatus>('output_status').then(status => {
      if (before===outputStatus.get()) outputStatus.set(status)
    }).catch(notify)
  },[])
  const deviceItems = [{id:'',name:'系统默认'},...devices]
  const pluginItems = [{id:'',name:'自动选择'},...plugins]
  const idleTarget = plugin
    ? (pluginItems.find(p => p.id===s.outputPlugin)?.name ?? '')
    : (deviceItems.find(d => d.id===s.outputDevice)?.name ?? '')
  return <div className="section output-settings">
    <div className="output-summary">
      <div className="output-live" role="status">
        {live?.rate ? <>{modes[live.mode]} · {live.rate/1000} kHz / {live.bits}-bit
          {live.bitPerfect && ' · 原生直通'}
          <small>{live.device}{live.mode==='plugin' && ' · 插件输入格式'}</small></> :
          <>{modes[s.outputMode]} · 等待播放{idleTarget && <small>{idleTarget}</small>}</>}
        {live?.fallbackReason && <small className="hint">{live.fallbackReason}</small>}
      </div>
      <Tool name="repeat" size={17} label="刷新设备和插件" onClick={refresh}/>
    </div>
    <div className="setting"><div className="segments">{(Object.keys(modes) as OutputMode[]).map(mode =>
      <button className={mode===s.outputMode?'on':''} key={mode} onClick={() => patch({outputMode:mode})}>{modes[mode]}</button>)}</div></div>
    <div className="setting">{plugin?'回退设备':'输出设备'}
      <Picker label="输出设备" loading={!devicesReady} items={deviceItems} value={s.outputDevice} choose={outputDevice => patch({outputDevice})}/>
    </div>
    {plugin && <>
      <div className="setting">输出插件
        <Picker label="输出插件" loading={!pluginsReady} items={pluginItems} value={s.outputPlugin} choose={outputPlugin => patch({outputPlugin})}/>
      </div>
      <div className="setting output-footer"><small>{plugins.some(p => !p.error)?'仅使用可信 DLL':'未检测到兼容插件'}</small>
        <button className="text-action" onClick={() => invoke('open_output_dir').catch(notify)}><Icon name="folder" size={16}/>打开插件目录</button>
      </div>
    </>}
  </div>
}

function KeyRows() {
  const s = session.use()
  const active = recording.use()
  const status = hotkeyStatus.use()
  useEffect(() => {
    const cancel = () => record(null)
    window.addEventListener('blur',cancel)
    return () => { window.removeEventListener('blur',cancel); cancel() }
  },[])
  return <>
    {status.media?.message && <small className="hint">{status.media.message}</small>}
    {(Object.keys(actions) as Action[]).map(action => <div className="setting key-row" key={action}>
      <span>{actions[action]}{status[action]?.message && <small className="hint">{status[action].message}</small>}</span>
      <button className="keycap" aria-label={'录制'+actions[action]} aria-pressed={active===action}
        onBlur={() => { if (recording.get()===action) record(null) }}
        onClick={() => record(action===active?null:action)}
        onKeyDown={e => {
          if (action!==active) return
          e.preventDefault()
          if (e.repeat) return
          if (e.key==='Escape' && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) { record(null); return }
          const key = shortcut(e.nativeEvent)
          if (key) bindKey(action,key)
        }}>{active===action?'请按组合键…':shortcutLabel(s.hotkeys[action]) || '未设置'}</button>
      <Tool name="close" size={13} label={'清除'+actions[action]} disabled={!s.hotkeys[action]} onClick={() => bindKey(action,'')}/>
    </div>)}
    <div className="setting"><small>修饰键 + 按键，或单独按媒体键</small>
      <button className="text-action" onClick={() => patch({hotkeys:initial.hotkeys})}>恢复默认</button></div>
  </>
}

function Settings({ close }: { close: () => void }) {
  const s = session.use()
  const lib = library.use()
  const busy = scanning.use()
  const toast = message.use()
  const range = (name:'font'|'intensity'|'lyricBlurRange', label:string, min:number, max:number) =>
    <label className="setting">{label}<span className="setting-range"><input type="range" min={min} max={max} value={s[name]}
      style={{ '--fill': (s[name]-min)/(max-min)*100+'%' } as CSSProperties}
      aria-label={label} onChange={e => patch({ [name]:e.target.valueAsNumber })}/><span>{s[name]}{name==='font'?' px':'%'}</span></span></label>
  const choice = (name:'tray'|'light', a:string, b:string) =>
    <div className="segments"><button className={!s[name]?'on':''} onClick={() => patch({[name]:false})}>{a}</button>
      <button className={s[name]?'on':''} onClick={() => patch({[name]:true})}>{b}</button></div>
  const toggle = (name:'blur'|'bilingual'|'aucdEnabled'|'globalHotkeys'|'captureMediaKeys', label:string) =>
    <div className="setting">{label}<button aria-label={label} role="switch" aria-checked={s[name]} onClick={() => patch({ [name]: !s[name] })}><i/></button></div>
  return <Modal className="settings" close={close}>
    <header><h2>设置</h2><Tool name="close" label="关闭设置" onClick={close}/></header>
    <h3>播放</h3>
    <div className="section">
      <div className="setting">音量
        <div className="setting-range">
          <Tool name={s.muted ? 'muted' : 'volume'} label={s.muted ? '取消静音' : '静音'} aria-pressed={s.muted} onClick={mute}/>
          <input type="range" aria-label="音量" min={0} max={100} value={Math.round(s.volume*100)}
            style={{ '--fill': s.volume*100+'%' } as CSSProperties} onChange={e => volume(e.target.valueAsNumber/100)}/>
          <span>{Math.round(s.volume*100)}%</span>
        </div>
      </div>
    </div>
    <h3>音频输出</h3>
    <OutputSettings/>
    <h3>快捷键</h3>
    <div className="section key-settings">
      {toggle('globalHotkeys','启用全局快捷键')}
      {toggle('captureMediaKeys','全局接管键盘多媒体键（Fn+ 媒体键）')}
      <KeyRows/>
    </div>
    <h3>外观</h3>
    <div className="section">
      <div className="setting">主题{choice('light','深色','浅色')}</div>
      {range('intensity','氛围背景强度',0,100)}
      {range('font','歌词字号',22,48)}
      {toggle('blur','歌词景深模糊')}
      {s.blur && range('lyricBlurRange','模糊范围（上下各）',5,45)}
      {toggle('bilingual','双语翻译')}
    </div>
    <h3>音乐资料库</h3>
    <div className="section">
      {lib.folders.map(({ path, enabled }) => <div key={path} className="setting folder">
        <label title={path}>
          <input type="checkbox" checked={enabled} onChange={e => setFolderEnabled(path, e.target.checked)}/>
          <Icon name="folder" size={17}/><span>{path}</span>
        </label>
        <Tool disabled={busy!==null} name="delete" size={17} label="移除文件夹" onClick={() => removeRoot(path)}/>
      </div>)}
      {fileFolders(lib).map(({ path, count, enabled }) => <div key={'filedir:' + path} className="setting folder">
        <label title={path + '（已添加 ' + count + ' 首）'}>
          <input type="checkbox" checked={enabled} onChange={e => setFileDirEnabled(path, e.target.checked)}/>
          <Icon name="folder" size={17}/><span>{path}</span>
        </label>
        <small className="folder-badge">{count} 首</small>
        <Tool disabled={busy!==null} name="delete" size={17} label="移除该文件夹下的歌曲" onClick={() => removeFileFolder(path)}/>
      </div>)}
      <div className="setting">
        <button className="text-action" disabled={busy!==null} onClick={pick}><Icon name="plus" size={16}/>添加文件夹</button>
        <button className="text-action" disabled={busy!==null || !scanPaths(lib).length} onClick={() => refreshLibrary()}>
          <Icon name="repeat" size={16}/>{busy===null?'重新扫描资料库':'扫描中 · '+busy}</button>
      </div>
    </div>
    <h3>频谱与外部工具</h3>
    <div className="section analysis-settings">
      <AnalysisSettings customDir={s.toolsDir}>
        {toggle('aucdEnabled','检测到 auCDtect.exe 时自动运行')}
      </AnalysisSettings>
    </div>
    <h3>窗口行为</h3>
    <div className="section"><div className="setting">关闭窗口时{choice('tray','退出','最小化到托盘')}</div></div>
    {toast && <div className="feedback">{toast}</div>}
  </Modal>
}

function Titlebar({ settings }: { settings: () => void }) {
  const [max,setMax] = useState(false)
  useEffect(() => {
    const resize = () => win.isMaximized().then(setMax).catch(notify)
    void resize()
    const unsubscribe = win.onResized(resize)
    return () => { void unsubscribe.then(stop => stop()) }
  }, [])
  return <div data-tauri-drag-region className="titlebar">
    <Tool label="设置" name="gear" size={15} onClick={settings}/>
    <div className="window-actions">
      <Tool label="最小化" name="min" size={14} onClick={() => win.minimize().catch(notify)}/>
      <Tool label={max ? '还原' : '最大化'} name={max ? 'restore' : 'max'} size={13} onClick={() => win.toggleMaximize().catch(notify)}/>
      <Tool label="关闭" name="close" size={15} onClick={() => win.close().catch(notify)}/>
    </div>
  </div>
}

const twilight = ['#556ab6','#318c98','#8964b7','#395486']
function Ambient({ track, intensity }: { track?: Track, intensity: number }) {
  const src = track?.cover ? convertFileSrc(track.cover) : ''
  const palette = track?.colors.length ? track.colors : twilight
  const [{ current, previous, colors }, setArt] = useState({ current:'', previous:'', colors:twilight })

  // Keep the last loaded image visible while a new cover is in flight.
  useEffect(() => {
    const show = (next: string) => {
      setArt(old => old.current === next ? old : {
        current:next, previous:old.current, colors:next ? palette : twilight
      })
    }
    if (!src) return show('')
    const image = new Image()
    image.onload = () => show(src)
    image.onerror = () => show('')
    image.src = src
    return () => { image.onload = image.onerror = null }
  }, [src, palette])

  useEffect(() => {
    if (!previous) return
    const timer = setTimeout(() => setArt(old => ({ ...old, previous:'' })), 800)
    return () => clearTimeout(timer)
  }, [previous])

  return <div className={current ? 'ambient' : 'ambient twilight'} aria-hidden="true" style={{ opacity:intensity/100 }}>
    <div className="ambient-art">
      {previous && <img key={previous} src={previous} alt="" className={current ? '' : 'leaving'}/>}
      {current && <img key={current} src={current} alt="" className="entering"/>}
    </div>
    {colors.map((color,i) => <i key={i} style={{ backgroundColor:color }}/>)}
  </div>
}

function App() {
  const [settings,setSettings] = useState(false)
  const lib = library.use()
  const s = session.use()
  const track = lib.tracks.find(t => t.path === s.last)
  const list = pane.use()
  const toast = message.use()
  const drop = dragging.use()
  useLayoutEffect(() => {
    document.documentElement.classList.toggle('light',s.light)
  },[s.light])
  // Keep WebView2 transport listeners alive while the player is hidden in the tray.
  useEffect(() => {
    if (!s.globalHotkeys || !navigator.locks) return
    const lock = new AbortController()
    void navigator.locks.request('aura-transport', {mode:'shared'}, () =>
      new Promise<void>(resolve => {
        if (lock.signal.aborted) resolve()
        else lock.signal.addEventListener('abort',() => resolve(),{once:true})
      })).catch(notify)
    return () => lock.abort()
  },[s.globalHotkeys])
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'F5') {
        e.preventDefault()
        if (!document.querySelector('dialog[open]') && !recording.get() && !e.repeat) void refreshLibrary()
        return
      }
      if (document.querySelector('dialog[open]') || (e.target as HTMLElement).closest('input,textarea,select,button,[role="button"]') || e.repeat) return
      if (e.code === 'Space') { e.preventDefault(); transport('toggle') }
      if (e.ctrlKey && e.code === 'ArrowRight') transport('next')
      if (e.ctrlKey && e.code === 'ArrowLeft') transport('prev')
    }
    window.addEventListener('keydown',key)
    return () => window.removeEventListener('keydown',key)
  },[])
  return <>
    <Ambient track={track} intensity={s.intensity}/>
    <Titlebar settings={() => setSettings(true)}/>
    <main id="stage">
      <Player track={track}/>
      <div className="right">
        <div className={'view ' + (list ? 'visible' : '')} inert={!list}><Library/></div>
        <div className={'view ' + (!list ? 'visible' : '')} inert={list}><Lyrics key={track?.path} track={track}/></div>
      </div>
    </main>
    {settings && <Settings close={() => setSettings(false)}/>}
    {toast && !settings && <div className="toast glass" role="status">{toast}</div>}
    {drop && <div className="drop glass"><Icon name="folder" size={42}/>松开以添加音乐</div>}
  </>
}

const root = createRoot(document.getElementById('root')!)
document.addEventListener('contextmenu',e => { if (!(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) e.preventDefault() })
async function start() {
  try {
    await boot()
    flushSync(() => root.render(<App/>))
  } catch (e) {
    root.render(<div className="center failure"><h2>无法载入资料库</h2><p>{String(e)}</p>
      <button className="pill" onClick={() => transport('quit')}>退出</button></div>)
  }
  // Hidden WebView2 windows may throttle requestAnimationFrame until first show.
  await document.fonts.ready
  await invoke('ready').catch(notify)
}
void start()
