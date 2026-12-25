import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core'
import { notify, patch, session, win } from './store'
import { Icon, Tool } from './ui'

interface Report {
  codec:string
  lossless:boolean
  rate:number
  bits:number|null
  effectiveBits:number|null
  nonSilent:number
  peak:number|null
  rms:number|null
  crest:number|null
  clipping:number
  cutoff:number|null
  bands:(number|null)[]
  clue:string
  basis:string
  encoder:string[]
}
interface Outcome {
  status:string
  verdict:string|null
  probability:number|null
  downsampled:boolean
  raw:string|null
}
interface Analysis { png:string, report:Report, aucdtect?:Outcome }

function precision(report:Report) {
  const {lossless,bits,effectiveBits,nonSilent} = report
  if (!lossless) return '有损编码不适用整数位深检测'
  if (effectiveBits===null || !bits) return '无可用的非静音整数样本或位深信息'
  const zeros = bits-effectiveBits
  return nonSilent.toLocaleString()+' 个非静音样本'+(zeros>0 ?
    '的低 '+zeros+' 位始终为零，可能由较低位深填充。' : '中未发现一致的低位填零。')
}

function Summary({report:r,aucdtect:a}:Analysis) {
  const db = (value:number|null) => value===null ? '−∞ dBFS' : value.toFixed(2)+' dBFS'
  const labels = ['< 16','16 – 18','18 – 20','> 20']
  return <div className="inspector-grid spectrum-cards">
    <section className="inspector-card">
      <h3>音源真实性线索<small>{r.codec.toUpperCase()} · {r.rate/1000} kHz</small></h3>
      <strong className={'clue'+(r.clue.startsWith('疑似')?' caution':'')}>{r.clue}</strong>
      <p>{r.basis}。频谱受母带和曲风影响，仅作参考。</p>
    </section>
    <section className="inspector-card" aria-live="polite">
      <h3>auCDtect<small>外部检测</small></h3>
      {a?.verdict ? <>
        <strong className="verdict">{a.verdict} · {a.probability}%</strong>
        {a.downsampled && <div className="converted">经降采样至 44.1kHz/16-bit，仅供参考</div>}
        <p>{a.raw}</p>
      </> : <p>{a?.status ?? '正在准备并运行外部检测…'}</p>}
    </section>
    <section className="inspector-card">
      <h3>高频截止估计<small>频带平均功率</small></h3>
      <strong className="cutoff">{r.cutoff===null?'信号不足':r.cutoff.toFixed(2)+' kHz'}</strong>
      {r.bands.map((value,i) => <div className="band" key={i}>
        <span>{labels[i]} kHz</span>
        <div>{value!==null && <i style={{width:Math.min(100,(value+120)/1.2)+'%'}}/>}</div>
        <span>{value===null?'N/A':(value<=-120?'≤ −120':value.toFixed(1))+' dBFS'}</span>
      </div>)}
      <p>按频点功率取平均，超出奈奎斯特频率的频段不计。截止估计采用峰值下 70 dB、最低 −100 dBFS 的门限。</p>
    </section>
    <section className="inspector-card">
      <h3>有效位深线索<small>低位填零检测</small></h3>
      {r.bits && <strong>{r.bits} bit{r.effectiveBits!==null && ' · 观测有效 '+r.effectiveBits+' bit'}</strong>}
      <p>{precision(r)}</p>
      <dl className="facts">
        <div><dt>采样峰值</dt><dd>{db(r.peak)}</dd></div>
        <div><dt>均方根 RMS</dt><dd>{db(r.rms)}</dd></div>
        <div><dt>峰均比 Crest</dt><dd>{r.crest===null?'—':r.crest.toFixed(2)+' dB'}</dd></div>
        <div><dt>近满幅采样 ≥ 99.99%</dt><dd>{r.clipping>0 && r.clipping<0.0001?'＜0.0001':r.clipping.toFixed(4)}%</dd></div>
      </dl>
    </section>
    <section className="inspector-card encoder">
      <h3>ENCODER<small>编码器与写入库 · 文件标签</small></h3>
      <p>{r.encoder.join(' · ') || '文件未标注编码器信息'}</p>
    </section>
  </div>
}

// Serialize restoration with pending toggles and any immediately reopened viewer.
let fullscreenQueue = Promise.resolve()

function useFullscreen() {
  const [fullscreen,setFullscreen] = useState<boolean>()
  const toggle = useRef(() => {})
  useLayoutEffect(() => {
    let initial:boolean, current:boolean
    let active = true
    fullscreenQueue = fullscreenQueue.then(async () => {
      initial = current = await win.isFullscreen()
      if (active) setFullscreen(current)
    }).catch(notify)
    toggle.current = () => {
      fullscreenQueue = fullscreenQueue.then(async () => {
        if (!active || current===undefined) return
        await win.setFullscreen(!current)
        current = !current
        if (active) setFullscreen(current)
      }).catch(notify)
    }
    return () => {
      active = false
      fullscreenQueue = fullscreenQueue.then(async () => {
        if (current!==initial) await win.setFullscreen(initial)
      }).catch(notify)
    }
  },[])
  return {fullscreen,toggle}
}

const width = 2560, height = 1280
interface View { scale:number, x:number, y:number }
interface ViewerProps { src:string, close:()=>void, save:()=>void, saving:boolean, status:string }

function Viewer({src,close,save,saving,status}:ViewerProps) {
  const dialog = useRef<HTMLDialogElement>(null)
  const canvas = useRef<HTMLDivElement>(null)
  const {fullscreen,toggle} = useFullscreen()
  const [size,setSize] = useState({w:0,h:0,dpr:1})
  const [view,setView] = useState<View|null>(null)
  const [drag,setDrag] = useState<{id:number,x:number,y:number}>()
  const {w,h,dpr} = size
  const fit = Math.min(w/width,h/height)*dpr
  const min = Math.min(fit,.25)
  const max = Math.max(fit,4)
  const scale = view?.scale ?? fit
  const limitX = Math.max(0,(width*scale/dpr-w)/2)
  const limitY = Math.max(0,(height*scale/dpr-h)/2)
  const clamp = (value:number,limit:number) => Math.max(-limit,Math.min(limit,value))
  const x = clamp(view?.x ?? 0,limitX)
  const y = clamp(view?.y ?? 0,limitY)

  useLayoutEffect(() => {
    const modal = dialog.current!
    modal.showModal()
    const measure = () => {
      const {width:w,height:h} = canvas.current!.getBoundingClientRect()
      setSize({w,h,dpr:window.devicePixelRatio})
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(canvas.current!)
    window.addEventListener('resize',measure)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize',measure)
      modal.close()
    }
  },[])

  function zoom(next:number,px=0,py=0,center=false) {
    const target = Math.min(max,Math.max(min,next))
    const ratio = target/scale
    setView({scale:target,x:(x-px)*ratio+(center?0:px),y:(y-py)*ratio+(center?0:py)})
  }
  function point(e:{clientX:number,clientY:number}) {
    const rect = canvas.current!.getBoundingClientRect()
    return [e.clientX-rect.left-w/2,e.clientY-rect.top-h/2] as const
  }
  useLayoutEffect(() => {
    const area = canvas.current!
    function wheel(e:WheelEvent) {
      e.preventDefault()
      const delta = e.deltaY*(e.deltaMode===1?16:e.deltaMode===2?h:1)
      if (!drag && delta) zoom(scale*Math.exp(-delta*.002),...point(e))
    }
    area.addEventListener('wheel',wheel,{passive:false})
    return () => area.removeEventListener('wheel',wheel)
  })

  const fsLabel = fullscreen?'退出全屏':'真全屏'
  return <dialog ref={dialog} className="spectrum-viewer" aria-label="频谱图查看器"
    onCancel={e => { e.preventDefault(); e.stopPropagation(); close() }}
    onKeyDown={e => {
      if (e.ctrlKey || e.metaKey || e.altKey) return
      switch (e.key.toLowerCase()) {
        case 'escape': close(); break
        case 'f': if (!e.repeat) toggle.current(); break
        case '0': setView(null); break
        case '1': zoom(1); break
        case '+': case '=': zoom(scale*1.25); break
        case '-': zoom(scale/1.25); break
        default: return
      }
      e.preventDefault()
      e.stopPropagation()
    }}>
    <div className="spectrum-hud">
      <span>2560 × 1280</span>
      <button title="适应屏幕 (0)" aria-pressed={!view} onClick={() => setView(null)}>适应屏幕</button>
      <button title="原图 (1)" aria-pressed={!!view && scale===1} onClick={() => zoom(1)}>100%</button>
      <Tool name="min" label="缩小 (-)" disabled={scale<=min} onClick={() => zoom(scale/1.25)}/>
      <output aria-label="缩放比例">{Math.round(scale*100)}%</output>
      <Tool name="plus" label="放大 (+)" disabled={scale>=max} onClick={() => zoom(scale*1.25)}/>
      <button title={fsLabel+' (F)'} disabled={fullscreen===undefined} onClick={() => toggle.current()}>
        <Icon name={fullscreen?'exitFullscreen':'fullscreen'} size={17}/>{fsLabel}</button>
      <button title="保存频谱图" aria-label="保存频谱图" disabled={saving} onClick={save}>
        <Icon name="download" size={17}/><span>{saving?'保存中…':'保存频谱图'}</span></button>
      <Tool name="close" label="关闭 (Esc)" onClick={close}/>
    </div>
    {status && <div role="status">{status}</div>}
    <div ref={canvas} className="spectrum-canvas"
      style={{cursor:drag?'grabbing':limitX || limitY?'grab':view?'zoom-out':'zoom-in'}}
      onPointerDown={e => {
        if (!e.isPrimary || e.button!==0 || !(limitX || limitY)) return
        e.currentTarget.setPointerCapture(e.pointerId)
        setDrag({id:e.pointerId,x:e.clientX-x,y:e.clientY-y})
      }}
      onPointerMove={e => {
        if (drag?.id===e.pointerId) setView({scale,x:clamp(e.clientX-drag.x,limitX),y:clamp(e.clientY-drag.y,limitY)})
      }}
      onLostPointerCapture={() => setDrag(undefined)}
      onDoubleClick={e => view && scale===1 ? setView(null) : zoom(1,...point(e),true)}>
      <img src={src} alt="彩虹频谱图" draggable={false} width={width} height={height}
        style={{transform:`translate3d(${x}px,${y}px,0) scale(${scale/dpr})`,transition:drag?'none':undefined}}/>
    </div>
  </dialog>
}

export function Spectrum({path}:{path:string}) {
  const {toolsDir,aucdEnabled} = session.use()
  const [attempt,retry] = useState(0)
  const [data,setData] = useState<Analysis>()
  const [zoom,setZoom] = useState(false)
  const [status,setStatus] = useState('')
  const [saving,setSaving] = useState(false)
  useEffect(() => {
    let active = true
    let pending = false
    setData(undefined)
    setZoom(false)
    setStatus('')
    const timer = window.setTimeout(() => {
      const onReady = new Channel<Analysis>()
      onReady.onmessage = partial => { if (active && pending) setData(partial) }
      pending = true
      invoke<Analysis>('analyze_track',{path,force:attempt>0,toolsDir,runAucdtect:aucdEnabled,onReady})
        .then(result => { if (active) setData(result) })
        .catch(e => { if (active) { setData(undefined); setStatus(String(e)) } })
        .finally(() => { pending=false })
    },attempt ? 0 : 300)
    return () => {
      active = false
      window.clearTimeout(timer)
      if (pending) void invoke('cancel_analysis').catch(notify)
    }
  },[path,attempt,toolsDir,aucdEnabled])

  const again = <button className="pill" disabled={saving} onClick={() => retry(n=>n+1)}>
    <Icon name="repeat" size={15}/>重新分析</button>
  if (!data) return <div className="center spectrum-slot" role="status">
    {status ? <><strong>分析未完成</strong><span>{status}</span>{again}</> : <>
      <div className="spectrum-loader">{[0,1,2,3,4,5,6].map(i => <i key={i} style={{animationDelay:-i*0.16+'s'}}/>)}</div>
      <strong>正在分析音频</strong><span>逐段计算声道频谱与动态，首次分析需要一些时间</span>
    </>}
  </div>
  const src = convertFileSrc(data.png)+'?v='+attempt
  async function save() {
    setSaving(true)
    setStatus('')
    try {
      const dir = await invoke<string | null>('save_spectrogram',{srcPngPath:data!.png,defaultDir:session.get().exportDir})
      if (dir) {
        patch({ exportDir: dir })
        setStatus('频谱图已保存')
      }
    } catch (e) { setStatus(String(e)) } finally { setSaving(false) }
  }
  return <div className="spectrum">
    <button className="spectrum-preview" title="放大查看频谱图" onClick={() => setZoom(true)}>
      <img src={src} alt="彩虹频谱图，点击查看原图" onError={() => setStatus('无法加载频谱图，请重新分析')}/>
    </button>
    <div className="inspector-actions">
      <span>2560 × 1280 · 点击放大</span>
      <button className="pill" onClick={save} disabled={saving}>{saving?'保存中…':'保存频谱图'}</button>
      {again}
    </div>
    {status && <div className="inspector-status" role="status">{status}</div>}
    <Summary {...data}/>
    {zoom && <Viewer src={src} close={() => setZoom(false)} save={save} saving={saving} status={status}/>}
  </div>
}
