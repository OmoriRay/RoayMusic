export type Field = 'title' | 'artist' | 'album' | 'track' | 'year' | 'genre' | 'comment' | 'lyrics'
export interface Row {
  tag:string
  index:number
  key:string
  value:string
  field:Field | null
  editable:boolean
}
export interface Metadata {
  primary:string
  keys:Record<Field,string>
  aliases:[Field,string[]][]
  rows:Row[]
}
export interface Cover {
  source:string
  format:string
  size:number
  width:number
  height:number
  bits:number
  preview:number[]
  hash:string
}
export interface Draft {
  rows:Row[]
  artwork?:Cover | null
  removeLrc?:{ text:string, shared:string[] }
}

export function first(rows:Row[], field:Field) {
  return rows.find(row => row.field===field)
}

export function append(meta:Metadata, rows:Row[], key='', value=''): Row[] {
  const index = Math.min(0,...rows.map(r => r.index))-1
  return [...rows,{ index, tag:meta.primary, key, value, editable:true, field:fieldOf(meta,key) }]
}
export function fieldOf(meta:Metadata, key:string) {
  const name = key.trim().toUpperCase()
  return (Object.keys(meta.keys) as Field[]).find(f => meta.keys[f].toUpperCase()===name)
    ?? meta.aliases.find(([,names]) => names.includes(name))?.[0] ?? null
}

export function advancedRows(rows:Row[]) {
  return rows.filter(row => !row.field && (row.index<0 || row.key.toUpperCase()!=='SYLT'))
}

export function reservedKey(meta:Metadata, row:Row) {
  return row.index<0 && !row.field && (row.key.trim().toUpperCase()==='SYLT' || !!fieldOf(meta,row.key))
}

export function setField(meta:Metadata, rows:Row[], field:Field, value:string) {
  const row = first(rows,field)
  if (row?.editable) {
    if (!value && row.index<0) return rows.filter(r => r!==row)
    return rows.map(r => r===row ? {...r,value} : r)
  }
  if (!value) return rows
  return [append(meta,rows,meta.keys[field],value).at(-1)!, ...rows]
}

export function edits(meta:Metadata, draft:Draft) {
  const current = new Map(draft.rows.map(row => [row.tag+'/'+row.index,row]))
  const changes = meta.rows.flatMap(({tag,index,value,editable}) => {
    if (!editable) return []
    const next = current.get(tag+'/'+index)?.value ?? null
    return next===value ? [] : [{tag,index,value:next || null}]
  })
  const additions = draft.rows.filter(row => row.index<0).map(r => [r.key,r.value])
  const artwork = draft.artwork === undefined ? null : {
    path:draft.artwork?.source ?? null, hash:draft.artwork?.hash ?? null
  }
  return changes.length || additions.length || artwork || draft.removeLrc ? {changes,additions,artwork} : null
}
