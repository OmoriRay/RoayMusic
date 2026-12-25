import test from 'node:test'
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

function setup(t) {
  // Resolve the extensionless Vite import when running store.ts directly in Node.
  const hooks = registerHooks({
    resolve(id, context, next) { return next(id === './model' ? './model.ts' : id, context) }
  })
  globalThis.window = { crypto, setTimeout: () => 0 }
  t.after(() => { hooks.deregister(); delete globalThis.window })
  mockWindows('main')
}

test('folder switches stop playback, prune the queue and restore cached favorites after restart', async t => {
  setup(t)
  const a = 'D:/A/song', b = 'D:/B/song', c = 'D:/B/other'
  const tracks = [a,b,c].map(path => ({path,duration:10000}))
  let library = { folders:['D:/A','D:/B'], files:[], tracks, excluded:[] }
  let session = { last:a, favorites:[b,a] }
  const commands = []
  let scan
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? library : session
    if (name === 'control') commands.push(args.command)
    if (name === 'modification_times') return [{[a]:2,[b]:1,[c]:3},[]]
    if (name === 'save_details') return {track:{path:args.path,title:'Edited',cover:'new.jpg'},warnings:[]}
    if (name === 'save') {
      if (args.library) library = structuredClone(args.data)
      else session = structuredClone(args.data)
    }
    if (name === 'scan') {
      scan = args
      return { folders:args.paths, files:[], tracks:tracks.slice(1), warnings:[], failed:[] }
    }
  }, {shouldMockEvents:true})
  const store = await import('../src/store.ts')
  await store.boot()
  assert.equal(store.pane.get(), false)
  assert.equal(store.session.get().likedOnly, false)
  assert.equal(store.position.get(), 0)
  assert.equal(store.session.get().sortBy, 'title')
  assert.equal(store.session.get().sortDir, 'asc')
  store.mute()
  store.volume(.35)
  assert.equal(store.session.get().muted, false)
  assert.equal(store.session.get().volume, .35)
  assert.equal(store.session.get().lyricBlurRange, 28)
  assert.equal(store.session.get().toolsDir, null)
  assert.equal(store.session.get().aucdEnabled, true)
  store.patch({toolsDir:'D:/Tools',aucdEnabled:false})
  store.play(a, tracks)
  await emit('playback', {path:a, playing:true, position:500, ended:false})
  store.enqueue(a)
  store.setFolderEnabled('D:/A', false)
  assert.equal(commands.at(-1).type, 'Stop')
  assert.equal(store.playing.get(), false)
  assert.equal(store.position.get(), 0)
  assert.equal(store.session.get().last, b)
  assert.equal(store.session.get().position, 0)
  store.transport('next')
  assert.equal(commands.at(-1).value.track.path, c)
  await emit('playback', {path:c, playing:true, position:0, ended:false})
  store.transport('next')
  assert.equal(commands.at(-1).value.track.path, b)
  await store.scan()
  assert.deepEqual(scan, {paths:['D:/B'], disabled:['D:/A']})
  await new Promise(resolve => setImmediate(resolve))
  const restart = await import('../src/store.ts?restart')
  await restart.boot()
  assert.equal(restart.session.get().toolsDir, 'D:/Tools')
  assert.equal(restart.session.get().aucdEnabled, false)
  assert.deepEqual(restart.library.get().tracks, tracks.slice(1))
  restart.setFolderEnabled('D:/B', false)
  assert.equal(restart.session.get().last, null)
  assert.deepEqual(restart.library.get().tracks, [])
  restart.setFolderEnabled('D:/A', true)
  assert.deepEqual(restart.library.get().tracks, [tracks[0]])
  assert.deepEqual(restart.session.get().favorites, [b,a])
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(library.folders.map(f => f.enabled), [true,false])
  const before = commands.length
  await restart.saveTrack(a,{})
  assert.deepEqual(restart.library.get().tracks,[{path:a,title:'Edited',cover:'new.jpg'}])
  assert.equal(restart.lyricRevision.get(),1)
  assert.equal(commands.length,before)
  assert.deepEqual(library.tracks.slice(1),tracks.slice(1))
  assert.equal(library.tracks[0].title,'Edited')
  restart.setFolderEnabled('D:/B', true)
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(restart.library.get().tracks,library.tracks)
  restart.patch({sortBy:'modified',sortDir:'desc'})
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(restart.library.get().tracks.map(t => t.path), [c,a,b])
  assert.equal(session.sortBy, 'modified')
  assert.equal(session.sortDir, 'desc')
  assert.equal(session.volume, .35)
  const visible = restart.library.get().tracks.filter(t => t.path !== a)
  restart.play(c, visible)
  await emit('playback', {path:c, playing:true, position:0, ended:false})
  restart.transport('next')
  assert.equal(commands.at(-1).value.track.path, b)
})

const tick = () => new Promise(resolve => setImmediate(resolve))
const songs = ['a','b'].map(path => ({path,duration:60000}))
const lib = { folders:[], files:['a','b'], tracks:songs, excluded:[] }

test('restore, idle events, resume, throttled progress, seek, pause and end', async t => {
  setup(t)
  let now = 0
  t.mock.method(performance,'now',() => now)
  const commands = [], saves = []
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? lib : {last:'a',position:12345,pane:true,likedOnly:true}
    if (name === 'control') commands.push(args.command)
    if (name === 'save') saves.push(args.data)
  }, {shouldMockEvents:true})
  const s = await import('../src/store.ts?playback')
  await s.boot()
  assert.equal(s.pane.get(),true)
  assert.equal(s.session.get().likedOnly,true)
  assert.equal(s.position.get(),12345)
  const event = async (position,fields={}) => {
    await emit('playback',{path:'a',playing:true,position,ended:false,...fields})
    await tick()
  }
  await event(0,{path:null,playing:false})
  s.transport('toggle')
  assert.deepEqual(commands.at(-1).value,{track:songs[0],at:12345,paused:false})
  await event(12345)
  now = 1950
  await event(14295)
  assert.equal(saves.length,1)
  now = 2000
  await event(14345)
  assert.equal(saves.at(-1).position,14345)
  s.seek(35000)
  assert.deepEqual(commands.at(-1),{type:'Seek',value:35000})
  await event(35000,{seeked:true})
  assert.equal(saves.at(-1).position,35000)
  await event(35123,{playing:false})
  assert.equal(saves.at(-1).position,35123)
  await event(60000,{playing:false,ended:true})
  assert.equal(saves.at(-1).position,0)
  assert.equal(commands.at(-1).value.at,0)
  await event(0,{path:'b'})
  assert.equal(saves.at(-1).last,'b')
  assert.equal(saves.at(-1).position,0)
})

for (const close of [true,false]) {
  test((close ? 'window close' : 'tray quit') + ' waits for final durable session save', async t => {
    setup(t)
    const calls = []
    let release, saved
    mockIPC((name,args) => {
      if (name === 'load') return args.library ? lib : {last:close?'a':'gone',position:99999,tray:!close}
      if (name === 'pause_snapshot') {
        calls.push(name)
        return close ? ['b',4567] : null
      }
      if (name === 'save') {
        calls.push(name)
        saved = args.data
        return new Promise(resolve => { release = resolve })
      }
      if (name === 'quit') calls.push(name)
    },{shouldMockEvents:true})
    const s = await import('../src/store.ts?close='+close)
    await s.boot()
    assert.equal(s.position.get(),close ? 60000 : 0)
    s.pane.set(true)
    s.patch({likedOnly:true})
    if (close) await emit('tauri://close-requested')
    else await emit('transport','quit')
    await tick()
    assert.deepEqual(calls,['pause_snapshot','save'])
    assert.equal(saved.position,close ? 4567 : 0)
    assert.equal(saved.last,close ? 'b' : 'a')
    assert.equal(saved.pane,true)
    assert.equal(saved.likedOnly,true)
    release()
    await tick()
    assert.deepEqual(calls,['pause_snapshot','save','quit'])
  })
}

test('failed final save reveals the window and allows retry without losing progress', async t => {
  setup(t)
  const calls = []
  let fail = true
  mockIPC((name,args) => {
    if (name === 'load') return args.library ? lib : {last:'a',position:1234}
    if (name === 'pause_snapshot') return null
    if (name === 'save') {
      assert.equal(args.data.position,1234)
      if (fail) throw new Error('disk full')
    }
    if (name === 'quit' || name === 'ready') calls.push(name)
  },{shouldMockEvents:true})
  const s = await import('../src/store.ts?retry')
  await s.boot()
  s.transport('quit')
  await tick()
  assert.deepEqual(calls,['ready'])
  assert.match(s.message.get(),/disk full/)
  fail = false
  s.transport('quit')
  await tick()
  assert.deepEqual(calls,['ready','quit'])
})

test('live output routing and recording use restored settings and preserve playback', async t => {
  setup(t)
  const commands = [], registrations = []
  mockIPC((name,args) => {
    if (name==='load') return args.library ? lib : {
      last:'a', position:3210, outputMode:'exclusive', outputDevice:'endpoint', captureMediaKeys:false,
      hotkeys:{toggle:'Win+F8'}
    }
    if (name==='control') commands.push(args.command)
    if (name==='configure_hotkeys') {
      registrations.push(args.config)
      return {toggle:{ok:false,message:'occupied'}}
    }
  }, {shouldMockEvents:true})
  const s = await import('../src/store.ts?output')
  await s.boot()
  assert.deepEqual(commands.at(-1),{type:'SetOutput',value:{mode:'exclusive',device:'endpoint',plugin:''}})
  assert.equal(registrations.at(-1).captureMediaKeys,false)
  assert.equal(registrations.at(-1).hotkeys.toggle,'Win+F8')
  assert.equal(s.hotkeyStatus.get().toggle.message,'occupied')
  s.record('mute')
  assert.equal(registrations.at(-1).recording,true)
  await emit('recorded-key','MediaStop')
  assert.equal(registrations.at(-1).recording,false)
  assert.equal(s.session.get().hotkeys.mute,'MediaStop')
  await emit('transport','mute')
  assert.equal(s.session.get().muted,true)
  await emit('transport','volUp')
  assert.equal(s.session.get().muted,false)
  assert.equal(Math.round(s.session.get().volume*100),85)
  s.patch({outputMode:'plugin',outputPlugin:'test.dll',outputDevice:''})
  assert.deepEqual(commands.at(-1),{type:'SetOutput',value:{mode:'plugin',device:'',plugin:'test.dll'}})
  const status = {mode:'shared',rate:48000,bits:32,device:'DAC',bitPerfect:false,fallbackReason:'plugin failed'}
  await emit('output-status',status)
  assert.deepEqual(s.outputStatus.get(),status)
  assert.equal(s.position.get(),3210)
})

test('dropping an audio file adds and immediately plays it, unsupported files notify clearly', async t => {
  setup(t)
  const commands = []
  const droppedPath = 'C:/Users/Test/Desktop/dropped.mp3'
  const droppedTrack = { path: droppedPath, title: 'Dropped Song', artist: '', album: '', duration: 12000, number: 0, format: 'MP3', bitrate: 320, cover: null, colors: [] }
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? lib : { last: 'a', likedOnly: true }
    if (name === 'control') commands.push(args.command)
    if (name === 'save' || name === 'configure_hotkeys') return {}
    if (name === 'scan') {
      if (args.paths[0] === droppedPath) {
        return { folders: [], files: [droppedPath], tracks: [droppedTrack], warnings: [], failed: [] }
      }
      return { folders: [], files: args.paths, tracks: [], warnings: [], failed: [] }
    }
  }, { shouldMockEvents: true })
  const s = await import('../src/store.ts?drop')
  await s.boot()
  await s.scan([droppedPath], true)
  assert.equal(s.session.get().likedOnly, false)
  assert.equal(commands.at(-1).type, 'PlayTrack')
  assert.equal(commands.at(-1).value.track.path, droppedPath)
  assert.match(s.message.get(), /正在播放 · Dropped Song/)
  const countBefore = commands.length
  await s.scan(['C:/Users/Test/Desktop/readme.txt'], true)
  assert.equal(commands.length, countBefore)
  assert.equal(s.message.get(), '未找到可播放的音频文件')
  s.removeTrack(droppedPath)
  assert.equal(s.library.get().files.includes(droppedPath), false)
  assert.equal(s.library.get().tracks.some(t => t.path === droppedPath), false)
  assert.equal(s.message.get(), '已从列表移除')
  // Dropping two files from the same folder groups into one toggleable/removable file-folder entry
  await s.scan([droppedPath], true)
  s.setFileDirEnabled('C:\\Users\\Test\\Desktop', false)
  assert.equal(s.library.get().tracks.some(t => t.path === droppedPath), false)
  s.setFileDirEnabled('C:\\Users\\Test\\Desktop', true)
  assert.equal(s.library.get().tracks.some(t => t.path === droppedPath), true)
  s.removeFileFolder('C:\\Users\\Test\\Desktop')
  assert.equal(s.library.get().files.includes(droppedPath), false)
  await new Promise(resolve => setImmediate(resolve))
})

test('pruneLibrary and refreshLibrary automatically clear deleted folders and tracks', async t => {
  setup(t)
  const goneFile = 'C:\\Desktop\\Gone\\vocal.wav'
  const okFile = 'D:\\Music\\keep.flac'
  let stored = {
    folders: ['D:\\Music'],
    files: [goneFile],
    tracks: [
      { path: okFile, title: 'Keep', artist: '', album: '', duration: 10000, number: 0, format: 'FLAC', bitrate: 900, cover: null, colors: [] },
      { path: goneFile, title: 'Gone', artist: '', album: '', duration: 10000, number: 0, format: 'WAV', bitrate: 1411, cover: null, colors: [] }
    ],
    excluded: []
  }
  let missingFiles = [goneFile]
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? stored : { last: goneFile }
    if (name === 'save') { if (args.library) stored = structuredClone(args.data) }
    if (name === 'configure_hotkeys' || name === 'control') return {}
    if (name === 'prune_missing') return { folders: [], files: missingFiles, tracks: missingFiles }
    if (name === 'scan') return { folders: ['D:\\Music'], files: [], tracks: [stored.tracks[0]], failed: [], missing: [], warnings: [] }
  }, { shouldMockEvents: true })
  const s = await import('../src/store.ts?prune')
  await s.boot()
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(s.library.get().files, [])
  assert.deepEqual(s.library.get().tracks.map(x => x.path), [okFile])
  assert.equal(s.session.get().last, okFile)
  missingFiles = []
  await s.refreshLibrary()
  assert.match(s.message.get(), /读取 1 首歌曲/)
  s.removeFolderView('D:\\Music')
  assert.deepEqual(s.library.get().folders, [])
  assert.deepEqual(s.library.get().tracks, [])
  await new Promise(resolve => setImmediate(resolve))
})

test('cold-start pending files and warm single-instance open-files events play immediately', async t => {
  setup(t)
  const commands = []
  const coldPath = 'C:\\Desktop\\cold.wav'
  const warmPath = 'C:\\Desktop\\warm.wav'
  const coldTrack = { path: coldPath, title: 'Cold Song', artist: '', album: '', duration: 15000, number: 0, format: 'WAV', bitrate: 1411, cover: null, colors: [] }
  const warmTrack = { path: warmPath, title: 'Warm Song', artist: '', album: '', duration: 15000, number: 0, format: 'WAV', bitrate: 1411, cover: null, colors: [] }
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? lib : { last: 'a' }
    if (name === 'control') commands.push(args.command)
    if (name === 'save' || name === 'configure_hotkeys') return {}
    if (name === 'take_pending_open') return [coldPath]
    if (name === 'scan') {
      const track = args.paths[0] === coldPath ? coldTrack : warmTrack
      return { folders: [], files: [track.path], tracks: [track], failed: [], missing: [], warnings: [] }
    }
  }, { shouldMockEvents: true })
  const s = await import('../src/store.ts?open-external')
  await s.boot()
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(commands.at(-1).type, 'PlayTrack')
  assert.equal(commands.at(-1).value.track.path, coldPath)
  await emit('open-files', [warmPath])
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(commands.at(-1).type, 'PlayTrack')
  assert.equal(commands.at(-1).value.track.path, warmPath)
  // Opening an already-loaded track plays directly without re-scanning
  await emit('open-files', [coldPath.toLowerCase()])
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(commands.at(-1).value.track.path, coldPath)
})

test('discrete settings flush immediately to disk without waiting for debounce', async t => {
  setup(t)
  const saves = []
  mockIPC((name, args) => {
    if (name === 'load') return args.library ? lib : { last: 'a' }
    if (name === 'save' && !args.library) saves.push(structuredClone(args.data))
    if (name === 'configure_hotkeys' || name === 'control') return {}
  }, { shouldMockEvents: true })
  const s = await import('../src/store.ts?immediate-save')
  await s.boot()
  saves.length = 0
  s.patch({ outputMode: 'exclusive', outputDevice: 'dac-1', exportDir: 'C:\\Users\\Test\\Desktop' })
  await tick()
  assert.equal(saves.length, 1)
  assert.equal(saves[0].outputMode, 'exclusive')
  assert.equal(saves[0].outputDevice, 'dac-1')
  assert.equal(saves[0].exportDir, 'C:\\Users\\Test\\Desktop')
})
