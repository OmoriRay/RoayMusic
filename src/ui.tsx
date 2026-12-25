import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type ButtonHTMLAttributes } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import type { Track } from './model'

const icons = {
  image:'M5 3H19Q21 3 21 5V19Q21 21 19 21H5Q3 21 3 19V5Q3 3 5 3ZM3 17L9 11L13 15L16 12L21 17M17 8A1.5 1.5 0 1 1 14 8A1.5 1.5 0 1 1 17 8',
  tag:'M3 4Q3 3 4 3H12L21 12Q22 13 21 14L14 21Q13 22 12 21L3 12ZM9 7.5A1.5 1.5 0 1 1 6 7.5A1.5 1.5 0 1 1 9 7.5',
  info:'M21 12A9 9 0 1 1 3 12A9 9 0 1 1 21 12M11 11H12V16M10.5 16H13.5M12 7.5V7.8',
  copy:'M9 9H20V21H9ZM15 6V3H4V15H6',
  spectrum:'M3 10V14M7.5 6V18M12 2V22M16.5 8V16M21 5V19',
  fullscreen:'M9 4H4V9M15 4H20V9M4 15V20H9M20 15V20H15',
  exitFullscreen:'M4 9H9V4M15 4V9H20M4 15H9V20M15 20V15H20',
  download:'M12 3V15M7 10L12 15L17 10M4 15V19Q4 21 6 21H18Q20 21 20 19V15',
  play: 'M6 4.8Q6 2.6 8 3.8L20 11Q21.8 12 20 13L8 20.2Q6 21.4 6 19.2Z',
  pause: 'M5 4Q5 3 6 3H9Q10 3 10 4V20Q10 21 9 21H6Q5 21 5 20ZM14 4Q14 3 15 3H18Q19 3 19 4V20Q19 21 18 21H15Q14 21 14 20Z',
  next: 'M3 5Q3 3 5 4L17 11V5Q17 4 18 4H20Q21 4 21 5V19Q21 20 20 20H18Q17 20 17 19V13L5 20Q3 21 3 19Z',
  prev: 'M21 5Q21 3 19 4L7 11V5Q7 4 6 4H4Q3 4 3 5V19Q3 20 4 20H6Q7 20 7 19V13L19 20Q21 21 21 19Z',
  heart: 'M12 21S2 15 2 8.7C2 3 9 1.8 12 6.6C15 1.8 22 3 22 8.7C22 15 12 21 12 21Z',
  repeat: 'M17 2L21 6L17 10M21 6H7Q3 6 3 10V12M7 22L3 18L7 14M3 18H17Q21 18 21 14V12',
  one: 'M17 2L21 6L17 10M21 6H7Q3 6 3 10M7 22L3 18L7 14M3 18H17Q21 18 21 14M10.5 10.5L12.5 9.5V14.5',
  shuffle: 'M3 6H5C11 6 13 18 18 18H21M18 15L21 18L18 21M3 18H5C7 18 8 16 10 14M14 9Q16 6 18 6H21M18 3L21 6L18 9',
  volume: 'M3 9H7L12 5V19L7 15H3ZM16 9Q19 12 16 15M19 6Q25 12 19 18',
  muted: 'M3 9H7L12 5V19L7 15H3ZM16 10L21 15M16 15L21 10',
  list: 'M4 5H20M4 11H14M4 17H11M19 10V17A2.5 2.5 0 1 1 16.5 14.5H19M19 10L22 11',
  gear: 'M10 2H14L14.8 4.5L17 5.5L19.5 5L21.5 8.5L19.6 10.3V13.7L21.5 15.5L19.5 19L17 18.5L14.8 19.5L14 22H10L9.2 19.5L7 18.5L4.5 19L2.5 15.5L4.4 13.7V10.3L2.5 8.5L4.5 5L7 5.5L9.2 4.5ZM15.5 12A3.5 3.5 0 1 1 8.5 12A3.5 3.5 0 1 1 15.5 12',
  min: 'M5 12H19', max: 'M5 5H19V19H5Z', restore: 'M8 8H19V19H8ZM5 15V5H15',
  close: 'M6 6L18 18M18 6L6 18', plus:'M5 12H19M12 5V19',
  folder: 'M2 7V6Q2 4 4 4H9L12 7H20Q22 7 22 9V18Q22 20 20 20H4Q2 20 2 18ZM2 10H22',
  search: 'M17 10.5A6.5 6.5 0 1 1 4 10.5A6.5 6.5 0 1 1 17 10.5M15 15L21 21',
  locate: 'M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12M12 2V5M12 19V22M2 12H5M19 12H22M14 12A2 2 0 1 1 10 12A2 2 0 1 1 14 12',
  note: 'M10 17V5L20 3V15M10 9L20 7M10 17A3.5 3 0 1 1 6.5 14H10M20 15A3.5 3 0 1 1 16.5 12H20',
  back:'M15 5L8 12L15 19', arrow:'M9 5L16 12L9 19',
  edit:'M4 16L16 4Q17 3 18 4L20 6Q21 7 20 8L8 20L3 21ZM14 6L18 10',
  delete:'M3 6H21M9 6V3H15V6M6 6L7 21H17L18 6M10 10V17M14 10V17',
  later:'M3 5H20M3 11H12M3 17H10M17 11V21M12 16H22',
  check:'M4 12L10 18L20 6',
  ascending:'M12 20V4M5 11L12 4L19 11',
  lyrics:'M3 6Q3 3 6 3H18Q21 3 21 6V15Q21 18 18 18H11L6 22V18Q3 18 3 15ZM8 9H16M8 13H13'
}
export type IconName = keyof typeof icons
export function Icon({ name, size = 20, filled = false }: { name: IconName, size?: number, filled?: boolean }) {
  const solid = ['play','pause','next','prev'].includes(name)
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill={solid || filled ? 'currentColor' : 'none'}
    stroke={solid ? 'none' : 'currentColor'} strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round">
    <path d={icons[name]}/>
  </svg>
}
export function Tool({ name, label, size, className = '', filled, ...props }: ButtonHTMLAttributes<HTMLButtonElement> &
  { name: IconName, label: string, size?: number, filled?: boolean }) {
  return <button title={label} aria-label={label} className={'tool ' + className} {...props}>
    <Icon name={name} size={size} filled={filled}/>
  </button>
}
export function Marquee({ children, active = true }: { children: string, active?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null)
  useLayoutEffect(() => {
    if (!active) return
    const box = ref.current!
    const text = box.firstElementChild as HTMLElement
    const observer = new ResizeObserver(() => {
      const distance = text.scrollWidth - box.clientWidth
      box.classList.toggle('overflowing', distance > 0)
      if (distance > 0) {
        text.style.setProperty('--travel', -distance+'px')
        text.style.animationDuration = Math.max(2, distance/30+1)+'s'
      }
    })
    observer.observe(box)
    observer.observe(text)
    return () => {
      observer.disconnect()
      box.classList.remove('overflowing')
    }
  }, [active, children])
  return <span className={active ? 'marquee active' : 'marquee'} ref={ref}><span key={children}>{children}</span></span>
}

const palettes = [
  ['#4e74c9', '#79c2d0', '#b7d7ff', '#7c6ee6'],
  ['#7b66cc', '#d484b8', '#f3c4df', '#6086d6'],
  ['#3c569e', '#6578cc', '#9be2f5', '#8b6fd1'],
  ['#cc7a8c', '#e6a682', '#ffe0c7', '#a674c4'],
  ['#398f9e', '#5fa6d6', '#b8f0e4', '#6378cf'],
  ['#5f68b8', '#9a72c7', '#e0c3fc', '#66a6db'],
] as const

function paletteIndex(seed: string) {
  let hash = 2166136261
  for (let i = 0; i < seed.length; i++) hash = Math.imul(hash ^ seed.charCodeAt(i), 16777619)
  return (hash >>> 0) % palettes.length
}

export function FallbackArt({ seed = '', variant = 'folder' }: { seed?: string, variant?: 'folder' | 'track' | 'thumb' }) {
  const [a, b, c, d] = palettes[paletteIndex(seed)]
  const style = { '--fa': a, '--fb': b, '--fc': c, '--fd': d } as CSSProperties
  if (variant === 'thumb') {
    return <div className="thumb art-fallback" style={style}>
      <Icon name="note" size={18}/>
    </div>
  }
  return <div className={'art-fallback ' + (variant === 'folder' ? 'folder-art-fallback' : 'detail-art-fallback')} style={style}>
    <svg className="art-waves" viewBox="0 0 200 200" preserveAspectRatio="none" aria-hidden="true">
      <path d="M-10 112 C 38 78, 72 146, 118 106 C 154 74, 182 118, 212 96"/>
      <path d="M-10 124 C 44 150, 88 86, 134 118 C 166 140, 188 102, 212 114"/>
      <path d="M-10 98 C 32 122, 84 68, 128 96 C 162 118, 186 84, 212 92"/>
    </svg>
    <div className="art-emblem">
      <Icon name="note" size={variant === 'folder' ? 28 : 34}/>
    </div>
  </div>
}

export function Artwork({ track, large = false }: { track?: Track, large?: boolean }) {
  const [bad, setBad] = useState('')
  if (track?.cover && track.cover !== bad)
    return <img className="cover" alt="" draggable={false} src={convertFileSrc(track.cover)} onError={() => setBad(track.cover!)}/>
  return large ? <div className="disc-art">
    <div className="record"><div className="label"><i/><i/><i/><i/><i/></div></div>
  </div> : <FallbackArt seed={track?.path || track?.title || ''} variant="thumb"/>
}
export function Modal({ close, children, className = '' }: { close: () => void, children: ReactNode, className?: string }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return <dialog ref={ref} className={'sheet glass ' + className} onCancel={e => { e.preventDefault(); e.stopPropagation(); close() }}
    onClick={e => { if (e.target === e.currentTarget) close() }}>
    <div className="sheet-inner">{children}</div>
  </dialog>
}

// Damped harmonic motion in CSS pixels (or unitless scale), retaining velocity on retarget.
export function useSpring(target: number, initial: number, paint: (x: number) => void, stiffness = 190, damping = 24) {
  const state = useRef({ x: initial, v: 0 })
  const render = useRef(paint)
  render.current = paint
  useEffect(() => {
    const point = state.current
    let request = 0
    let prev = performance.now()
    const tick = (now: number) => {
      const dt = Math.min(.032, (now - prev)/1000)
      prev = now
      point.v += (stiffness*(target-point.x)-damping*point.v)*dt
      point.x += point.v*dt
      if (Math.abs(target-point.x) + Math.abs(point.v) < .0005) { point.x = target; point.v = 0 }
      else request = requestAnimationFrame(tick)
      render.current(point.x)
    }
    request = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(request)
  }, [target, stiffness, damping])
  return state
}
