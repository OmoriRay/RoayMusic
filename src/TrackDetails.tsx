import { useEffect, useMemo, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { clock, type Track } from './model'
import { onQuit, patch, saveTrack, scanning, session } from './store'
import { FallbackArt, Icon, Modal, Tool } from './ui'
import { Spectrum } from './Spectrum'
import { advancedRows, append, edits, reservedKey, first, setField, type Cover, type Draft, type Field, type Metadata, type Row } from './trackDraft'

interface Details {
  revision:string
  filename:string
  codec:string
  duration:number
  size:number
  bitrate:number | null
  channels:number | null
  rate:number | null
  depth:number | null
  external:string | null
  metadata:Metadata
  cover:Cover | null
  removable:boolean
  warnings:string[]
}
interface Props { tracks:Track[], byPath:Map<string,Track>, index:number, close:()=>void }
interface Prompt { title:string, text:string, action:string, accept:()=>void }
const tabs = [['文件属性与标签','info'],['专辑封面','image'],['高级标签','tag'],['频谱与体检','spectrum']] as const
const labels:Record<Exclude<Field,'lyrics'>,string> = {
  title:'标题',artist:'艺术家',album:'唱片集 / 专辑',track:'音轨号',year:'年份',genre:'流派',comment:'注释'
}
const bytes = (n:number) => n>=1048576 ? (n/1048576).toFixed(2)+' MB' : (n/1024).toFixed(2)+' KB'
const rate = (n:number | null) => n ? n/1000+' kHz' : '—'
const ms = (n:number) => clock(n)+'.'+String(n%1000).padStart(3,'0')

function Facts({items}:{items:[string,string][]}) {
  return <dl className="facts">{items.map(([name,value]) =>
    <div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}</dl>
}

function FileInfo({data,path,copy,fail}:{data:Details,path:string,copy:(s:string)=>void,fail:(e:unknown)=>void}) {
  const {channels,depth,bitrate,metadata} = data
  const embedded = metadata.rows.some(r => r.field==='lyrics' || r.key==='SYLT')
  return <div className="inspector-card file-facts">
    <h3><Icon name="info" size={16}/>文件信息</h3>
    <strong>{data.filename}</strong>
    <div className="file-path">
      <span title={path}>{path}</span>
      <Tool name="copy" label="复制完整路径" size={16} onClick={() => copy(path)}/>
      <Tool name="folder" label="在文件夹中打开" size={17} onClick={() => invoke('reveal',{path}).catch(fail)}/>
    </div>
    <Facts items={[
      ['编码格式',data.codec],['时长',ms(data.duration)],['文件大小',bytes(data.size)],
      ['平均比特率',bitrate ? bitrate+' kbps':'—'],
      ['声道',channels===2 ? '立体声' : channels===1 ? '单声道' : channels ? channels+' 声道':'—'],
      ['采样率',rate(data.rate)],['位深度',depth ? depth+' Bit':'—'],
      ['歌词来源',data.external ?? (embedded ? '<内嵌歌词>':'无歌词')]
    ]}/>
  </div>
}

function CommonTags({meta,rows,update}:{meta:Metadata,rows:Row[],update:(rows:Row[])=>void}) {
  function editor(field:keyof typeof labels) {
    const value = first(rows,field)?.value ?? ''
    const set = (text:string) => update(setField(meta,rows,field,text))
    return <label className={'field-'+field}>{labels[field]}
      {field==='comment' ? <textarea rows={2} value={value} onChange={e => set(e.target.value)}/>
        : <input value={value} inputMode={field==='track' || field==='year' ? 'numeric':'text'}
            placeholder={field==='year' ? 'YYYY' : '未填写'} onChange={e => set(e.target.value)}/>}
    </label>
  }
  return <div className="inspector-card common-tags">
    <h3><Icon name="edit" size={16}/>标签信息<small>{meta.primary}</small></h3>
    {editor('title')}{editor('artist')}{editor('album')}
    <div className="track-year">{editor('track')}{editor('year')}</div>
    {editor('genre')}{editor('comment')}
  </div>
}

function CoverPreview({art}:{art:Cover}) {
  const src = useMemo(() => {
    let binary = ''
    for (let i=0;i<art.preview.length;i+=8192) binary += String.fromCharCode(...art.preview.slice(i,i+8192))
    return 'data:image/jpeg;base64,'+btoa(binary)
  },[art])
  return <img src={src} alt="专辑封面"/>
}

function ArtworkTab({data,draft,change,pick,saveCover}:{
  data:Details,draft:Draft,change:(art?:Cover|null)=>void,pick:()=>void,saveCover:(art:Cover)=>void
}) {
  const art = draft.artwork===undefined ? data.cover : draft.artwork
  return <div className="art-inspector">
    <div className="art-preview">{art ? <CoverPreview art={art}/> : <FallbackArt seed={data.filename} variant="track"/>}</div>
    <div className="inspector-card">
      <h3>专辑封面{draft.artwork!==undefined && <small>{art?'待嵌入':'待删除'}</small>}</h3>
      <Facts items={[
        ['来源',art?.source ?? '无封面'],['封面格式',art?.format.toUpperCase() ?? '—'],
        ['宽度',art ? art.width+' px':'—'],['高度',art ? art.height+' px':'—'],
        ['每像素位数',art ? art.bits+' Bit':'—'],['原始大小',art ? bytes(art.size):'—']
      ]}/>
      <div className="inspector-actions">
        <button className="pill" onClick={pick}><Icon name="folder" size={16}/>选择图片</button>
        <button className="pill" disabled={!art} onClick={() => art && saveCover(art)}>
          <Icon name="download" size={16}/>保存封面</button>
        <button className="pill danger" disabled={!data.removable || draft.artwork===null} onClick={() => change(null)}>
          <Icon name="delete" size={16}/>删除内嵌封面</button>
        {draft.artwork!==undefined && <button className="text-action" onClick={() => change()}>还原</button>}
      </div>
      <p>保存时仅更改正面封面，保留其他图片和外部文件。</p>
    </div>
  </div>
}

function RawTags({meta,rows,update,copy}:{meta:Metadata,rows:Row[],update:(rows:Row[])=>void,copy:(s:string)=>void}) {
  const extra = advancedRows(rows)
  return <>
    <div className="raw-heading"><strong>高级标签 · {extra.length}</strong><small>{meta.primary}</small>
      <button className="pill" onClick={() => update(append(meta,rows))}><Icon name="plus" size={16}/>添加标签</button>
    </div>
    <div className="raw-table">
      <div className="raw-row"><span>键</span><span>值</span></div>
      {extra.map(row => {
        const patch = (delta:Partial<Row>) => update(rows.map(r => r===row ? {...r,...delta}:r))
        return <div className="raw-row" key={row.tag+'/'+row.index}>
          {row.index<0 ? <input aria-label="新标签键" autoFocus placeholder="标签名" value={row.key}
            aria-invalid={reservedKey(meta,row)} onChange={e => patch({key:e.target.value})}/> :
            <span className="raw-key" title={row.key}>{row.key}
              {row.tag!==meta.primary && <small>{row.tag}</small>}
              {!row.editable && <small>只读</small>}
            </span>}
          <textarea aria-label={row.key+' 值'} rows={1} value={row.value} readOnly={!row.editable}
            onChange={e => patch({value:e.target.value})}/>
          <div>
            <Tool name="copy" size={15} label="复制值" onClick={() => copy(row.value)}/>
            <Tool name="delete" size={15} label="删除标签" disabled={!row.editable} onClick={() => update(rows.filter(r => r!==row))}/>
          </div>
        </div>
      })}
      {!extra.length && <p>暂无高级标签，可添加作曲者、专辑艺术家或自定义标签。</p>}
    </div>
  </>
}

export function TrackDetails({tracks,byPath,index:initial,close}:Props) {
  const [index,setIndex] = useState(initial)
  const [tab,setTab] = useState(0)
  const [data,setData] = useState<Details>()
  const [draft,setDraft] = useState<Draft>({rows:[]})
  const [prompt,setPrompt] = useState<Prompt>()
  const [busy,setBusy] = useState('')
  const [status,setStatus] = useState('')
  const [attempt,retry] = useState(0)
  const scanningNow = scanning.use()!==null
  const [saved,setSaved] = useState('')
  const path = tracks[index].path
  const track = byPath.get(path) ?? tracks[index]
  const title = [track.title,track.artist.trim()].filter(Boolean).join(' - ')
  const meta = data?.metadata
  const conflict = meta && draft.rows.find(row => reservedKey(meta,row))
  const changes = meta && edits(meta,draft)
  const lyric = first(draft.rows,'lyrics')?.value ?? ''
  const sylt = meta?.rows.some(r => r.key==='SYLT' && !r.editable)
  const fail = (e:unknown) => setStatus(String(e))

  useEffect(() => {
    if (!saved) return
    const timer = window.setTimeout(() => setSaved(''),2000)
    return () => window.clearTimeout(timer)
  },[saved])

  function load(info:Details, warnings:string[] = []) {
    setData(info)
    setDraft({rows:info.metadata.rows})
    setStatus([...warnings,...info.warnings].join(' · '))
  }
  useEffect(() => {
    let live = true
    setStatus('')
    invoke<Details>('track_details',{path}).then(info => {
      if (live) load(info)
    }).catch(e => { if (live) fail(e) })
    return () => { live=false }
  },[path,attempt])

  function leave(accept:()=>void) {
    if (busy) return
    if (changes) setPrompt({title:'放弃未保存的更改？',text:'此歌曲的标签、歌词和封面更改将丢失。',action:'放弃更改',accept})
    else accept()
  }
  useEffect(() => {
    onQuit(leave)
    return () => onQuit()
  })
  function move(step:number) {
    leave(() => { setSaved(''); setData(undefined); setDraft({rows:[]}); setStatus(''); setIndex(index+step) })
  }
  function update(rows:Row[]) {
    const removeLrc = first(rows,'lyrics')?.value===draft.removeLrc?.text ? draft.removeLrc : undefined
    setSaved('')
    setDraft({...draft,rows,removeLrc})
    setStatus('')
  }
  function setLyrics(text:string) {
    update(setField(meta!,draft.rows,'lyrics',text))
  }
  async function run(label:string,fn:()=>Promise<void>) {
    setSaved('')
    setBusy(label)
    setStatus('')
    try { await fn() } catch (e) { fail(e) } finally { setBusy('') }
  }
  function copy(text:string) {
    navigator.clipboard.writeText(text).then(() => setStatus('已复制')).catch(fail)
  }
  function pick(lyrics:boolean) {
    void run('选择文件…',async () => {
      const picked = await invoke<string|Cover|null>('pick_attachment',{lyrics})
      if (typeof picked==='string') setLyrics(picked)
      else if (picked) setDraft({...draft,artwork:picked})
    })
  }
  function saveCover(art:Cover) {
    void run('正在保存封面…',async () => {
      const dir = await invoke<string | null>('save_cover',{
        path,customCoverPath:draft.artwork?.source,hash:art.hash,defaultDir:session.get().exportDir
      })
      if (dir) {
        patch({ exportDir: dir })
        setSaved('封面已保存')
      }
    })
  }
  function embed() {
    void run('读取歌词…',async () => {
      const sibling = await invoke<NonNullable<Draft['removeLrc']>>('sibling_lyrics',{path})
      const accept = () => setDraft({...draft,rows:setField(meta!,draft.rows,'lyrics',sibling.text),removeLrc:sibling})
      setPrompt({title:'嵌入并删除外部歌词？',action:'确认嵌入',accept,
        text:(sibling.shared.length ? '以下音频共用此歌词，删除后将无法再读取它。\n'+sibling.shared.join('、')+'\n\n' : '')+
          '将替换当前歌词草稿。保存并校验成功后才会删除同名 .lrc，继续修改歌词会取消删除。'})
    })
  }
  function save() {
    void run('正在保存…',async () => {
      const warnings = await saveTrack(path,{revision:data!.revision, edits:changes, delete:draft.removeLrc?.shared ?? null})
      const info = await invoke<Details>('track_details',{path}).catch(e => {
        setData(undefined)
        setDraft({rows:[]})
        throw [...warnings,'已保存，重新读取失败 · '+e].join(' · ')
      })
      load(info,warnings)
      setSaved('已保存')
    })
  }
  const quality = [track.format,data?.depth && data.depth+' Bit',data?.rate && rate(data.rate),
    !data?.depth && track.bitrate && track.bitrate+' kbps'].filter(Boolean).join(' · ')
  return <Modal className="inspector" close={() => leave(close)}>
    <header><h2 title={title}>{title}</h2><span className="quality">{quality}</span>
      <Tool name="close" label="关闭详细信息" onClick={() => leave(close)} disabled={!!busy}/></header>
    <div className="segments" role="group" aria-label="详细信息">
      {tabs.map(([label,icon],i) => <button key={label} title={label} aria-label={label} aria-pressed={tab===i} className={tab===i?'on':''}
        disabled={!!busy} onClick={() => setTab(i)}><Icon name={icon} size={18}/></button>)}
    </div>
    <div className="inspector-body" key={path+tab} inert={!!busy}>
      {!data || !meta ? <div className="center">{status ?
        <button className="pill" onClick={() => retry(n=>n+1)}>重新读取</button> : '正在读取歌曲…'}</div> :
        tab===0 ? <>
          <div className="inspector-grid">
            <FileInfo data={data} path={path} copy={copy} fail={fail}/>
            <CommonTags meta={meta} rows={draft.rows} update={update}/>
          </div>
          <div className="inspector-card lyric-editor">
            <h3><Icon name="lyrics" size={17}/>内嵌歌词<small>{lyric?'已填写':'无文本'}{sylt && ' · 含只读 SYLT'}</small></h3>
            <textarea aria-label="内嵌歌词" placeholder="输入歌词或导入 .lrc 文件" spellCheck={false} rows={5}
              value={lyric} onChange={e => setLyrics(e.target.value)}/>
            <p>{data.external ? '外部歌词优先播放 · '+data.external : '没有同名外部 .lrc 文件'}</p>
            <div className="inspector-actions">
              <button className="pill" onClick={() => pick(true)}>导入 .lrc</button>
              <button className="pill danger" disabled={!draft.rows.some(r => r.editable && r.field==='lyrics')}
                onClick={() => update(draft.rows.filter(r => r.field!=='lyrics' || !r.editable))}>清空内嵌歌词</button>
              {data.external && (draft.removeLrc ?
                <button className="pill danger" onClick={() => setDraft({...draft,removeLrc:undefined})}>撤销删除外部文件</button> :
                <button className="pill" onClick={embed}>嵌入外部 .lrc 并删除外部文件</button>)}
            </div>
          </div>
        </> : tab===1 ? <ArtworkTab data={data} draft={draft} change={artwork => setDraft({...draft,artwork})}
          pick={() => pick(false)} saveCover={saveCover}/>
        : tab===2 ? <RawTags meta={meta} rows={draft.rows} update={update} copy={copy}/>
        : <Spectrum path={path}/>}
    </div>
    {saved && <div className="saved-notice glass" role="status"><Icon name="check" size={16}/>{saved}</div>}
    {conflict && <div className="inspector-status" role="alert">请在「文件属性与标签」中管理 {conflict.key}，并修改或删除高级标签中的重名项。</div>}
    {(busy || status || draft.removeLrc || scanningNow) && <div className="inspector-status" role="status">
      {busy || status || (draft.removeLrc ? '保存并校验后将删除同名 .lrc 文件' : '资料库扫描完成后可保存')}
    </div>}
    <footer>
      <button disabled={!!busy || !index} onClick={() => move(-1)}><Icon name="back" size={16}/>上一首</button>
      <span>{index+1} / {tracks.length}</span>
      <button disabled={!!busy || index===tracks.length-1} onClick={() => move(1)}>下一首<Icon name="arrow" size={16}/></button>
      <button className="pill cancel" disabled={!!busy} onClick={() => leave(close)}>取消</button>
      <button className="pill save" disabled={!!busy || !changes || !!conflict || scanningNow} onClick={save}>保存更改</button>
    </footer>
    {prompt && <Modal className="compact confirm" close={() => setPrompt(undefined)}>
      <header><h2>{prompt.title}</h2></header><p>{prompt.text}</p>
      <div className="inspector-actions">
        <button className="pill" onClick={() => setPrompt(undefined)}>取消</button>
        <button className="pill danger" onClick={() => { setPrompt(undefined); prompt.accept() }}>{prompt.action}</button>
      </div>
    </Modal>}
  </Modal>
}
