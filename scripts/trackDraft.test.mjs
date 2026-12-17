import test from 'node:test'
import assert from 'node:assert/strict'
import {advancedRows, append, edits, first, reservedKey, setField} from '../src/trackDraft.ts'

const tag='VorbisComments'
const artist = {tag, index:0, key:'ARTIST', field:'artist', value:'甲', editable:true}
const meta = {
  aliases:[['lyrics',['UNSYNCEDLYRICS','USLT','©LYR']]],
  primary:tag, keys:{artist:'ARTIST',lyrics:'LYRICS'},
  rows:[artist,{...artist,index:1,value:'乙'},{tag:'Id3v2',index:0,key:'XBIN',editable:false,field:null,value:'binary'}]
}

test('common and raw fields share one draft, retaining duplicate identity and read-only entries', () => {
  let rows=setField(meta,meta.rows,'artist','')
  assert.deepEqual(edits(meta,{rows}).changes,[{tag,index:0,value:null}])
  rows=setField(meta,rows,'artist','甲')
  assert.equal(edits(meta,{rows}),null)
  rows=setField(meta,rows,'artist','丙')
  assert.equal(rows[1].value,'乙')
  rows=append(meta,rows,'lyrics','导入')
  assert.equal(first(rows,'lyrics').value,'导入')
  rows=setField(meta,rows,'lyrics','编辑')
  assert.deepEqual(edits(meta,{rows}),{
    changes:[{tag,index:0,value:'丙'}], additions:[['lyrics','编辑']],artwork:null
  })
  assert.deepEqual(edits(meta,{rows:rows.filter(row => row.index!==1)}).changes,
    [{tag,index:0,value:'丙'},{tag,index:1,value:null}])
})

test('clearing a new field restores clean state and cover and sidecar actions stay dirty independently', () => {
  const rows=setField(meta,setField(meta,meta.rows,'lyrics','歌词'),'lyrics','')
  assert.equal(edits(meta,{rows}),null)
  assert.deepEqual(edits(meta,{rows,artwork:null}).artwork,{path:null,hash:null})
  assert.deepEqual(edits(meta,{rows,artwork:{source:'pic.png',hash:'abc'}}).artwork,{path:'pic.png',hash:'abc'})
  assert.ok(edits(meta,{rows,removeLrc:{text:'歌词',shared:[]}}))
})

test('advanced edits retain common rows, lyrics and original indices', () => {
  const common = ['title','artist','album','track','year','genre','comment','lyrics'].map((field,index) =>
    ({...artist,index,field,key:field==='lyrics'?'UNSYNCEDLYRICS':field.toUpperCase()}))
  const extra = ['ENCODER','ALBUMARTIST','COMPOSER','REPLAYGAIN_TRACK_GAIN','CUSTOM'].map((key,i) =>
    ({...artist,index:i+10,field:null,key}))
  const rows = [...common,{...artist,index:9,field:null,key:'SYLT',editable:false},...extra]
  const original = {...meta,rows}
  assert.deepEqual(advancedRows(common),[])
  assert.deepEqual(advancedRows(rows),extra)
  const changed = rows.map(r => r===extra[2] ? {...r,value:'作曲者'} : r)
  const composer = {tag,index:12,value:'作曲者'}
  assert.deepEqual(edits(original,{rows:changed}).changes,[composer])
  const both = setField(original,changed,'lyrics','新歌词')
  assert.deepEqual(edits(original,{rows:both}).changes,[{tag,index:7,value:'新歌词'},composer])
  assert.deepEqual(edits(original,{rows:both.filter(r => r!==extra[4])}).changes.at(-1),{tag,index:14,value:null})
})

test('new advanced keys stay editable while reserved aliases block saving', () => {
  const blank = append(meta,[])[0]
  for (const key of [' Artist ','Lyrics','unsyncedlyrics','uslt','©lyr','SYLT']) {
    const row = {...blank,key}
    assert.deepEqual(advancedRows([row]),[row])
    assert.equal(reservedKey(meta,row),true)
  }
  assert.equal(reservedKey(meta,{...blank,key:'ALBUMARTIST'}),false)
  assert.equal(reservedKey(meta,setField(meta,[],'lyrics','新歌词')[0]),false)
})
