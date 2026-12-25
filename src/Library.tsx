import { useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { invoke } from '@tauri-apps/api/core'
import { type Track, clock, dirName, parentDir, scanPaths, sortLabels } from './model'
import { library, session, favorite, play, playing, enqueue, pick, notify, scanning, patch, pruneLibrary, removeTrack, removeFolderView, rescanFolder } from './store'
import { Artwork, FallbackArt, Icon, Tool, Marquee } from './ui'
import { TrackDetails } from './TrackDetails'

type Menu = { kind: 'track', path: string, x: number, y: number } | { kind: 'folder', dir: string, x: number, y: number }
const rowHeight = 68

function TrackList({ tracks, open, locate, handled, searching }: {
  tracks: Track[], open: (menu: Menu) => void, locate: number, handled: React.RefObject<number>, searching: boolean
}) {
  const ref = useRef<HTMLDivElement>(null)
  const [top, setTop] = useState(0)
  const [height, setHeight] = useState(640)
  const [selected, select] = useState('')
  const [hovered, hover] = useState('')
  const { last, favorites, pane } = session.use()
  const target = pane && !searching ? last : null
  const previous = useRef<string | null>(null)
  const active = playing.use()
  const start = Math.max(0,Math.floor(top/rowHeight)-5)
  const end = start + Math.ceil(height/rowHeight) + 10
  useLayoutEffect(() => {
    const root = ref.current!
    const observer = new ResizeObserver(() => setHeight(root.clientHeight))
    observer.observe(root)
    return () => observer.disconnect()
  }, [])
  useLayoutEffect(() => {
    const root = ref.current!
    if (locate) return
    root.scrollTop = 0
    setTop(0)
  }, [locate,tracks])
  useLayoutEffect(() => {
    const requested = locate && locate !== handled.current
    if (!requested && target === previous.current) return
    previous.current = target
    if (!target) return
    if (requested) handled.current = locate
    const index = tracks.findIndex(t => t.path === target)
    if (index < 0) return
    const root = ref.current!
    root.scrollTop = (index+.5)*rowHeight-root.clientHeight/2
    setTop(root.scrollTop)
  }, [target,locate,tracks,handled])
  return <div className="track-list" ref={ref} onScroll={e => setTop(e.currentTarget.scrollTop)}>
    <div style={{ height: tracks.length*rowHeight, position:'relative' }}>
      {tracks.slice(start,end).map((t,i) => {
        const current = last === t.path
        const liked = favorites.includes(t.path)
        return <div key={t.path} role="button" tabIndex={0}
          className={'track ' + (current ? 'current ' : '') + (selected === t.path ? 'chosen' : '')}
          style={{ top: (start+i)*rowHeight, height: rowHeight-4 }}
          onMouseEnter={() => hover(t.path)} onMouseLeave={() => hover('')}
          onClick={() => select(t.path)} onDoubleClick={() => play(t.path,tracks)}
          onKeyDown={e => { if (e.key==='Enter' && e.target === e.currentTarget) play(t.path,tracks) }}
          onContextMenu={e => { e.preventDefault(); open({ kind: 'track', path:t.path,x:e.clientX,y:e.clientY }) }}>
          <div className="art-small"><Artwork track={t}/>
            {current && <span className={'equalizer ' + (active ? '' : 'paused')}><i/><i/><i/><i/></span>}
          </div>
          <div className="info">
            <strong><Marquee active={hovered === t.path}>{t.title}</Marquee></strong>
            <p><Marquee active={hovered === t.path}>{[t.artist || '未知艺术家', t.album].filter(Boolean).join(' · ')}</Marquee></p>
          </div>
          <span className="format" title={[t.format,t.bitrate ? t.bitrate+' kbps' : '',t.number ? '音轨 '+t.number : ''].filter(Boolean).join(' · ')}>{t.format}</span>
          <Tool className={liked ? 'liked' : 'row-heart'} filled={liked} size={16} name="heart" label={liked ? '取消喜欢' : '我喜欢'}
            onClick={() => favorite(t.path)} onDoubleClick={e => e.stopPropagation()}/>
          <span className="duration">{clock(t.duration)}</span>
        </div>
      })}
    </div>
  </div>
}

type SortKey = keyof typeof sortLabels
const sortKeys = Object.keys(sortLabels) as SortKey[]

function SortMenu({ value, onChange }: { value: SortKey, onChange: (key: SortKey) => void }) {
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)
  const [open,setOpen] = useState(false)

  useLayoutEffect(() => {
    if (!open) return
    const button = trigger.current!
    const panel = menu.current!
    const rect = button.getBoundingClientRect()
    const below = rect.bottom + 6
    const above = rect.top - panel.offsetHeight - 6
    const maxTop = innerHeight - panel.offsetHeight - 8
    const top = below > maxTop && above >= 8 ? above : Math.min(below,maxTop)
    const centerX = rect.left + rect.width / 2
    const menuWidth = panel.offsetWidth
    panel.style.left = Math.max(12,Math.min(centerX - menuWidth / 2,window.innerWidth - menuWidth - 12))+'px'
    panel.style.top = Math.max(8,top)+'px'
    panel.querySelector<HTMLButtonElement>('[aria-checked=true]')!.focus()

    function dismiss(e: Event) {
      if (e.target instanceof Node && (panel.contains(e.target) || button.contains(e.target))) return
      if (e.type !== 'pointerdown') button.focus({ preventScroll:true })
      setOpen(false)
    }
    window.addEventListener('pointerdown',dismiss,true)
    window.addEventListener('scroll',dismiss,true)
    window.addEventListener('resize',dismiss)
    return () => {
      window.removeEventListener('pointerdown',dismiss,true)
      window.removeEventListener('scroll',dismiss,true)
      window.removeEventListener('resize',dismiss)
    }
  },[open])

  function close() {
    setOpen(false)
    trigger.current!.focus()
  }
  function navigate(e: React.KeyboardEvent<HTMLDivElement>) {
    if (e.key === 'Tab') return close()
    if (e.key === 'Escape') {
      e.preventDefault()
      return close()
    }
    const items = Array.from(e.currentTarget.querySelectorAll('button'))
    const index = items.indexOf(e.target as HTMLButtonElement)
    let next: number
    switch (e.key) {
      case 'ArrowDown': next = (index+1)%items.length; break
      case 'ArrowUp': next = (index+items.length-1)%items.length; break
      case 'Home': next = 0; break
      case 'End': next = items.length-1; break
      default: return
    }
    e.preventDefault()
    items[next].focus()
  }
  return <>
    <button ref={trigger} className="sort-trigger" aria-label={'排序方式，'+sortLabels[value]}
      aria-haspopup="menu" aria-expanded={open} aria-controls={open ? 'sort-menu' : undefined}
      onClick={() => setOpen(!open)} onKeyDown={e => {
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault()
          setOpen(true)
        }
      }}>
      {sortLabels[value]}<Icon name="arrow" size={12}/>
    </button>
    {open && createPortal(<div ref={menu} id="sort-menu" className="context glass sort-menu"
      role="menu" aria-label="排序方式" onKeyDown={navigate}>
      {sortKeys.map(key => <button key={key} role="menuitemradio" aria-checked={key === value}
        tabIndex={-1} onClick={() => {
          close()
          if (key !== value) onChange(key)
        }}>
        {sortLabels[key]}{key === value && <Icon name="check" size={14}/>}
      </button>)}
    </div>,document.body)}
  </>
}

export function Library() {
  const lib = library.use()
  const { favorites, last, sortBy, sortDir, likedOnly, folderView, activeFolder } = session.use()
  const busy = scanning.use()
  const [query,setQuery] = useState('')
  // The first non-empty list consumes request 1. Filtering cancels it.
  const [locate,setLocate] = useState(1)
  const handled = useRef(0)
  const [menu,setMenu] = useState<Menu>()
  const [details,setDetails] = useState<{ tracks:Track[], index:number }>()
  const q = useDeferredValue(query.trim().toLocaleLowerCase())
  const byPath = useMemo(() => new Map(lib.tracks.map(t => [t.path,t])), [lib.tracks])
  const folderGroups = useMemo(() => {
    const map = new Map<string, { dir: string, name: string, tracks: Track[] }>()
    for (const t of lib.tracks) {
      const dir = parentDir(t.path)
      const key = dir.toLowerCase()
      const existing = map.get(key)
      if (existing) existing.tracks.push(t)
      else map.set(key, { dir, name: dirName(dir), tracks: [t] })
    }
    return [...map.values()].sort((a,b) => a.name.localeCompare(b.name, 'zh-CN', { numeric:true }))
  }, [lib.tracks])
  const visibleFolders = useMemo(() =>
    q ? folderGroups.filter(g => (g.name + ' ' + g.dir).toLowerCase().includes(q)) : folderGroups,
  [folderGroups, q])
  const currentGroup = useMemo(() =>
    activeFolder ? folderGroups.find(g => g.dir.toLowerCase() === activeFolder.toLowerCase()) ?? null : null,
  [folderGroups, activeFolder])
  const tracks = useMemo(() => {
    const liked = new Set(favorites)
    const source = folderView
      ? (currentGroup?.tracks ?? [])
      : likedOnly ? lib.tracks.filter(t => liked.has(t.path)) : lib.tracks
    return q ? source.filter(t => [t.title,t.artist,t.album,t.format].join(' ').toLowerCase().includes(q)) : source
  }, [lib.tracks, folderView, currentGroup, likedOnly, favorites, q])
  function switchView(mode: 'all' | 'liked' | 'folders') {
    patch({
      folderView: mode === 'folders',
      activeFolder: null,
      ...(mode !== 'folders' ? { likedOnly: mode === 'liked' } : {})
    })
    setQuery('')
    setLocate(0)
  }
  useEffect(() => {
    if (folderView && activeFolder && lib.tracks.length && !currentGroup) patch({ activeFolder: null })
  }, [folderView, activeFolder, lib.tracks.length, currentGroup])
  useEffect(() => {
    function dismiss(e: KeyboardEvent) { if (e.key === 'Escape') setMenu(undefined) }
    window.addEventListener('keydown',dismiss)
    return () => window.removeEventListener('keydown',dismiss)
  }, [])
  const empty = !lib.tracks.length
  const inactive = empty && lib.folders.length > 0 && !scanPaths(lib).length
  const t = menu?.kind === 'track' ? byPath.get(menu.path) : undefined
  const f = menu?.kind === 'folder' ? folderGroups.find(g => g.dir === menu.dir) : undefined
  const showingFolderList = folderView && !currentGroup
  return <section className="library glass">
    <div className="toolbar">
      <div className="segments" role="group" aria-label="歌曲筛选">
        <Tool name="list" size={14} label="全部歌曲" aria-pressed={!folderView && !likedOnly} className={!folderView && !likedOnly ? 'on' : ''} onClick={() => switchView('all')}/>
        <Tool name="heart" label="我喜欢" size={14} filled={!folderView && likedOnly} aria-pressed={!folderView && likedOnly} className={!folderView && likedOnly ? 'on' : ''} onClick={() => switchView('liked')}/>
        <Tool name="folder" size={14} label="按文件夹" aria-pressed={folderView} className={folderView ? 'on' : ''} onClick={() => switchView('folders')}/>
      </div>
      <label className="search"><Icon name="search" size={14}/>
        <input aria-label="搜索" placeholder={showingFolderList ? '搜索文件夹' : '搜索歌曲、艺术家或专辑'} value={query} onChange={e => { setQuery(e.target.value); setLocate(0) }}/>
        {query && <Tool name="close" label="清空" size={14} onClick={() => setQuery('')}/>}
      </label>
      <Tool name="locate" size={14} label="定位正在播放" disabled={!last}
        onClick={() => { switchView('all'); setLocate(handled.current+1) }}/>
    </div>
    {(!empty || busy !== null) && <div className="caption">
      {currentGroup && <Tool name="back" size={14} label="返回文件夹列表" onClick={() => { patch({ activeFolder: null }); setQuery(''); setLocate(0) }}/>}
      {currentGroup && <strong title={currentGroup.dir}>{currentGroup.name}</strong>}
      <span>{busy !== null ? '扫描中 · '+busy : showingFolderList ? visibleFolders.length+' 个文件夹' : tracks.length+' 首'}</span>
      {!empty && !showingFolderList && <div className="sort">
        <SortMenu value={sortBy} onChange={key => {
          setLocate(0)
          patch({ sortBy:key })
        }}/>
        <button className={'sort-direction '+sortDir} aria-label={sortDir === 'asc' ? '升序，切换为降序' : '降序，切换为升序'}
          title={sortDir === 'asc' ? '切换为降序' : '切换为升序'} onClick={() => {
          setLocate(0)
          patch({ sortDir:sortDir === 'asc' ? 'desc' : 'asc' })
        }}><Icon name="ascending" size={14}/></button>
      </div>}
    </div>}
    {showingFolderList ? (visibleFolders.length ? <div className="folder-grid">
      {visibleFolders.map(g => {
        const lead = g.tracks.find(item => item.cover) ?? g.tracks[0]
        return <div key={g.dir} className="folder-card" role="button" tabIndex={0}
          onClick={() => { patch({ activeFolder: g.dir }); setQuery(''); setLocate(0) }}
          onKeyDown={e => { if (e.key === 'Enter' && e.target === e.currentTarget) { patch({ activeFolder: g.dir }); setQuery(''); setLocate(0) } }}
          onContextMenu={e => { e.preventDefault(); setMenu({ kind: 'folder', dir: g.dir, x: e.clientX, y: e.clientY }) }}>
          <div className="folder-art">
            {lead?.cover ? <Artwork track={lead}/> : <FallbackArt seed={g.dir} variant="folder"/>}
            <span className="folder-count">{g.tracks.length} 首</span>
            <button className="folder-play" aria-label={'播放文件夹 ' + g.name} title="播放全部"
              onClick={e => { e.stopPropagation(); play(g.tracks[0].path, g.tracks) }}>
              <Icon name="play" size={16}/>
            </button>
          </div>
          <div className="folder-meta">
            <strong>{g.name}</strong>
            <p title={g.dir}>{g.dir}</p>
          </div>
        </div>
      })}
    </div> : <div className="center welcome">
      <div className="stack"><div/><div/><div><Icon name="folder" size={42}/></div></div>
      <strong>{q ? '未找到匹配文件夹' : inactive ? '音乐文件夹已停用' : '暂无音乐文件夹'}</strong>
      <span>{q ? '试试其他关键词' : inactive ? '在「设置 → 音乐资料库」中勾选文件夹即可恢复' : '拖入音频文件或文件夹即可自动分类'}</span>
      {empty && !q && <button className="pill primary" disabled={busy !== null} onClick={pick}><Icon name="folder" size={18}/>添加音乐文件夹</button>}
    </div>) : tracks.length ? <TrackList tracks={tracks} open={setMenu} locate={q || (likedOnly && !folderView) ? 0 : locate} handled={handled} searching={!!(query.trim() || q)}/>
      : <div className="center welcome">
        <div className="stack"><div/><div/><div><Icon name={likedOnly && !empty ? 'heart' : 'note'} size={42}/></div></div>
        <strong>{q ? '未找到匹配项' : busy !== null ? '正在读取音乐…' :
          inactive ? '音乐文件夹已停用' : empty ? '拖入音频文件或文件夹' : '还没有喜欢的歌曲'}</strong>
        <span>{q ? '试试其他关键词' : inactive ? '在「设置 → 音乐资料库」中勾选文件夹即可恢复' :
          empty ? 'FLAC · ALAC · WAV · MP3 · AAC · OGG · OPUS' : '点击歌曲旁的爱心收藏'}</span>
        {empty && !q && <button className="pill primary" disabled={busy !== null} onClick={pick}><Icon name="folder" size={18}/>添加音乐文件夹</button>}
      </div>}
    {menu && (t || f) && createPortal(<div className="backdrop" onClick={() => setMenu(undefined)} onContextMenu={() => setMenu(undefined)}>
      <div className="context glass" style={{ left:menu.x, top:menu.y }} ref={el => {
        if (!el) return
        el.style.left = Math.min(menu.x,innerWidth-el.offsetWidth-10)+'px'
        el.style.top = Math.min(menu.y,innerHeight-el.offsetHeight-10)+'px'
      }}>
        {t && <>
          <button onClick={() => play(t.path,tracks)}><Icon name="play"/>播放</button>
          <button onClick={() => enqueue(t.path)}><Icon name="later"/>下一首播放</button>
          <hr/>
          <button onClick={() => invoke('reveal',{path:t.path}).catch(notify)}><Icon name="folder"/>在文件夹中打开</button>
          <button onClick={() => setDetails({ tracks,index:tracks.indexOf(t) })}><Icon name="info"/>详细信息</button>
          <hr/>
          <button className="danger" onClick={() => removeTrack(t.path)}><Icon name="delete"/>从列表移除</button>
        </>}
        {f && <>
          <button onClick={() => play(f.tracks[0].path, f.tracks)}><Icon name="play"/>播放</button>
          <button onClick={() => void rescanFolder(f.dir)}><Icon name="repeat"/>重新扫描</button>
          <hr/>
          <button onClick={() => invoke('reveal',{path:f.dir}).catch(e => { notify(e); void pruneLibrary(true) })}><Icon name="folder"/>在文件夹中打开</button>
          <hr/>
          <button className="danger" onClick={() => removeFolderView(f.dir)}><Icon name="delete"/>从列表移除</button>
        </>}
      </div>
    </div>, document.body)}
    {details && createPortal(<TrackDetails {...details} byPath={byPath} close={() => setDetails(undefined)}/>, document.body)}
  </section>
}

