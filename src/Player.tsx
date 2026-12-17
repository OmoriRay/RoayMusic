import { useEffect, useLayoutEffect, useRef, useState, useMemo, type CSSProperties } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { clock, edgeDepth, parseLyrics, type Line, type Track } from './model'
import { session, playing, position, seek, favorite, pane, transport, patch, notify, lyricRevision } from './store'
import { Artwork, Tool, useSpring, Icon, Marquee } from './ui'

function Cover({ track, active }: { track?: Track, active: boolean }) {
  const ref = useRef<HTMLDivElement>(null)
  const [layers, setLayers] = useState([track])
  useLayoutEffect(() => {
    setLayers(old => (old.at(-1)?.cover ?? '') === (track?.cover ?? '') ? old : [...old.slice(-1), track])
  }, [track])
  useSpring(active ? 1 : .92, .92, x => { if (ref.current) ref.current.style.transform = 'scale(' + x + ')' }, 210, 19)
  return <div className={'album ' + (active ? 'active' : '')} ref={ref}>
    {layers.map(t => <div key={t?.cover || 'disc'} className="layer"><Artwork large track={t}/></div>)}
  </div>
}

function Scrubber({ duration }: { duration: number }) {
  const ms = position.use()
  const [drag, setDrag] = useState<number>()
  const [hover, setHover] = useState<number>()
  const value = Math.min(drag ?? ms, duration)
  const preview = drag ?? hover
  const percent = (v: number) => (100*v/(duration || 1)) + '%'
  return <div className="scrubber">
    <div className="range-wrap">
      {preview !== undefined && duration > 0 && <output className="glass" style={{ left: percent(preview) }}>{clock(preview)}</output>}
      <input type="range" aria-label="播放进度" min={0} max={duration} step={1} value={value} disabled={!duration}
        style={{ '--fill': percent(value) } as CSSProperties}
        onPointerMove={e => {
          const r = e.currentTarget.getBoundingClientRect()
          setHover(Math.min(1, Math.max(0,(e.clientX-r.left)/r.width))*duration)
        }}
        onPointerDown={e => { e.currentTarget.setPointerCapture(e.pointerId); setDrag(value) }}
        onChange={e => {
          if (drag === undefined) seek(e.target.valueAsNumber)
          else setDrag(e.target.valueAsNumber)
        }}
        onPointerUp={e => { seek(e.currentTarget.valueAsNumber); setDrag(undefined); setHover(undefined) }}
        onPointerCancel={() => setDrag(undefined)} onPointerLeave={() => setHover(undefined)}
        onKeyDown={e => { if (['ArrowLeft','ArrowRight'].includes(e.key)) {
          e.preventDefault(); seek(ms + (e.key === 'ArrowLeft' ? -5000 : 5000))
        } }}/>
    </div>
    <div className="time"><span>{clock(value)}</span><span>{clock(duration)}</span></div>
  </div>
}

export function Player({ track }: { track?: Track }) {
  const active = playing.use()
  const { favorites, mode } = session.use()
  const list = pane.use()
  const liked = !!track && favorites.includes(track.path)
  return <section className="player">
    <Cover track={track} active={active}/>
    <div className="details">
      <div className="info" key={track?.path}><h1 title={track?.title}><Marquee>{track?.title || 'RoayMusic'}</Marquee></h1>
        <p><Marquee>{track ? [track.artist || '未知艺术家', track.album].filter(Boolean).join(' · ') : '本地音乐播放器'}</Marquee></p>
      </div>
      <Tool name="heart" label={liked ? '取消喜欢' : '我喜欢'} size={28} filled={liked} className={liked ? 'liked' : ''}
        disabled={!track} onClick={() => track && favorite(track.path)}/>
    </div>
    <Scrubber key={track?.path} duration={track?.duration ?? 0}/>
    <div className="controls" onClick={e => {
      if (e.detail > 0) (e.target as Element).closest('button')?.blur()
    }}>
      <Tool name={mode === 'list' ? 'repeat' : mode} className={mode === 'list' ? '' : 'selected'}
        label={{ list:'列表循环', one:'单曲循环', shuffle:'随机播放' }[mode]}
        onClick={() => {
          const next = ({ list:'one', one:'shuffle', shuffle:'list' } as const)[mode]
          patch({ mode:next }); notify({ list:'列表循环', one:'单曲循环', shuffle:'随机播放' }[next])
        }}/>
      <Tool name="prev" label="上一首" size={26} disabled={!track} onClick={() => transport('prev')}/>
      <Tool name={active ? 'pause' : 'play'} size={32} className="play glass" label={active ? '暂停' : '播放'} onClick={() => transport('toggle')}/>
      <Tool name="next" label="下一首" size={26} disabled={!track} onClick={() => transport('next')}/>
      <Tool name="list" label={list ? '显示歌词' : '显示资料库'} aria-pressed={list} className={list ? 'selected' : ''} onClick={() => pane.set(!list)}/>
    </div>
  </section>
}

function Words({ line, end }: { line: Line, end: number }) {
  const time = position.use()
  return line.words.map((w,i) => {
    const fraction = Math.max(0, Math.min(1, (time-w.at)/Math.max(1,(w.end ?? end)-w.at)))
    return <span key={i} className="word" style={{ '--lit': fraction*100+'%' } as CSSProperties}>{w.text}</span>
  })
}

export function Lyrics({ track }: { track?: Track }) {
  const revision = lyricRevision.use()
  const [source, setSource] = useState('')
  const [hold, setHold] = useState(false)
  const timer = useRef<number>(0)
  const box = useRef<HTMLDivElement>(null)
  const changeRange = useRef<((percent: number) => void) | null>(null)
  const { blur, lyricBlurRange, font, bilingual } = session.use()
  const lines = useMemo(() => parseLyrics(source), [source])
  const timed = lines.length && lines[0].at >= 0
  const active = position.useSelected(ms => {
    let lo = 0, hi = lines.length
    while (lo < hi) {
      const mid = (lo+hi) >>> 1
      if (lines[mid].at <= ms) lo = mid+1
      else hi = mid
    }
    return timed ? lo-1 : -1
  })
  const [target, setTarget] = useState(0)
  const centered = useRef(false)
  const scroll = useSpring(target, 0, y => { if (box.current && !hold) box.current.scrollTop = y })
  useEffect(() => {
    let live = true
    setHold(false)
    if (track) invoke<string>('lyrics', { path: track.path }).then(text => { if (live) setSource(text) }).catch(e => {
      if (live) { setSource(''); notify(e) }
    })
    return () => { live = false; clearTimeout(timer.current) }
  }, [track?.path,revision])
  useLayoutEffect(() => {
    const root = box.current
    if (!root) return
    const rows = Array.from(root.children, node => ({ node:node as HTMLElement, center:0, half:0, depth:0 }))
    let height = 0, range = lyricBlurRange
    // Scroll events cover both native scrolling and the playback spring. Only
    // remeasure line boxes when they change, before any filter writes.
    const paint = () => {
      if (!height) return
      const top = root.scrollTop
      for (const row of rows) {
        const y = row.center - top
        const depth = y < -row.half || y > height + row.half ? 0 : edgeDepth(y, height, range)
        if (depth === row.depth) continue
        row.depth = depth
        row.node.style.filter = depth ? `blur(calc(var(--softness) * ${depth}))` : ''
      }
    }
    const observer = new ResizeObserver(() => {
      height = root.clientHeight
      for (const row of rows) {
        row.half = row.node.offsetHeight / 2
        row.center = row.node.offsetTop + row.half
      }
      paint()
    })
    observer.observe(root)
    for (const row of rows) observer.observe(row.node)
    changeRange.current = percent => { range = percent; paint() }
    root.addEventListener('scroll', paint)
    return () => {
      changeRange.current = null
      observer.disconnect()
      root.removeEventListener('scroll', paint)
    }
  }, [lines])
  useLayoutEffect(() => { changeRange.current?.(lyricBlurRange) }, [lyricBlurRange])
  useLayoutEffect(() => {
    const root = box.current
    if (!root || !timed || hold) return
    const item = root.children[Math.max(0,active)] as HTMLElement
    function center() {
      const y = item.offsetTop + (item.offsetHeight - root!.clientHeight)/2
      if (!centered.current) {
        centered.current = true
        scroll.current.x = y
        root!.scrollTop = y
      }
      setTarget(y)
    }
    center()
    const observer = new ResizeObserver(center)
    observer.observe(root); observer.observe(item)
    return () => observer.disconnect()
  }, [active, lines, hold, timed, font, bilingual])
  if (!lines.length) return <div className="center empty-lyrics"><Icon name="lyrics" size={42}/>
    <strong>{track ? '暂无歌词' : '尚未播放'}</strong>
    <span>{track ? '可在歌曲旁放置同名 .lrc 文件' : '打开资料库，选择一首歌曲'}</span>
    <button className="pill" onClick={() => pane.set(true)}>打开资料库</button>
  </div>
  return <div ref={box} className={'lyrics' + (timed ? '' : ' plain') + (blur ? ' depth' : '')}
    style={{ fontSize:font, '--band':lyricBlurRange+'%' } as CSSProperties}
    onWheel={() => {
      if (!timed) return
      setHold(true)
      clearTimeout(timer.current)
      timer.current = window.setTimeout(() => {
        scroll.current.x = box.current?.scrollTop ?? 0
        scroll.current.v = 0
        setTarget(scroll.current.x)
        setHold(false)
      }, 2800)
    }}>
    {lines.map((line,i) => {
      const current = active === i
      return <button className={'line ' + (current ? 'current' : '')} key={i}
        disabled={!timed} onClick={() => { seek(line.at); setHold(false); setTarget(box.current!.scrollTop); scroll.current.x = box.current!.scrollTop }}>
        <div>{current && line.words.length ? <Words line={line} end={lines[i+1]?.at ?? (line.words.at(-1)!.at+1200)}/> : line.text}</div>
        {bilingual && line.translation && <small>{line.translation}</small>}
      </button>
    })}
  </div>
}
