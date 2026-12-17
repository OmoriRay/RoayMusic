import test from 'node:test'
import assert from 'node:assert/strict'
import { restoreSession, shortcut, shortcutLabel, parseLyrics, initial, empty, adjacent, merge, removeFolder, reconcile, restoreLibrary, sortTracks,
  folderFilter, scanPaths, edgeDepth } from '../src/model.ts'

test('six library orders, numeric titles, format then bitrate and missing dates last', () => {
  const tracks = [
    { title:'Song 10', artist:'A', album:'C', duration:20, format:'MP3', bitrate:128, modified:5 },
    { title:'Song 2', artist:'C', album:'B', duration:30, format:'FLAC', bitrate:900 },
    { title:'Song 1', artist:'B', album:'A', duration:10, format:'MP3', bitrate:320, modified:8 }
  ]
  const order = (sortBy, sortDir='asc') =>
    sortTracks([...tracks], {sortBy, sortDir}).map(t => tracks.indexOf(t))
  assert.deepEqual(order('title'), [2,1,0])
  assert.deepEqual(order('artist'), [0,2,1])
  assert.deepEqual(order('album'), [2,1,0])
  assert.deepEqual(order('duration','desc'), [1,0,2])
  assert.deepEqual(order('quality'), [1,0,2])
  assert.deepEqual(order('modified'), [0,2,1])
  assert.deepEqual(order('modified','desc'), [2,0,1])
})

test('lyric bands are symmetric, viewport-relative and leave a clear middle', () => {
  const depth = y => edgeDepth(y, 500, initial.lyricBlurRange)
  assert.equal(initial.lyricBlurRange, 28)
  assert.deepEqual([0,70,140,250,360,430,500].map(depth), [1,.5,0,0,0,.5,1])
  assert.ok(depth(35) > depth(70) && depth(70) > depth(105))
  assert.equal(edgeDepth(140,1000,28), depth(70))
  assert.equal(edgeDepth(70,500,10), 0)
})

test('enhanced, bilingual, offset and repeated lyric timestamps', () => {
  const lines = parseLyrics('[offset:+50]\n[00:01.5]<00:01.50>我<00:02.01>们<00:03.00>\n[00:01.500]Us\n[00:04][00:05]副歌\n[00:06]风[00:06.55]声')
  assert.deepEqual(lines.map(l => l.at), [1450,3950,4950,5950])
  assert.equal(lines[0].translation, 'Us')
  assert.equal(lines[0].words[1].end, 2950)
  assert.equal(lines[3].words[1].at, 6500)
  assert.equal(parseLyrics('untimed')[0].at, -1)
  assert.deepEqual(parseLyrics('[ar:歌手]'), [])
})
test('overlapping roots, individual drops and failed scans', () => {
  const batch = { folders:['D:/a','D:/a/b','D:/ab'], files:['D:/a/x'], failed:[], warnings:[],
    tracks: ['D:/a/x','D:/a/b/c','D:/ab/c','D:/a/c'].map(path => ({path})) }
  const lib = merge(empty,batch,false)
  assert.equal(merge(lib,batch,false).tracks.length,4)
  assert.equal(removeFolder(lib,'D:/a').tracks.length,3)
  const offline = merge(lib,{...batch,tracks:[],failed:['D:/a']},true)
  assert.equal(offline.tracks.length,3)
})
test('legacy roots default on and disabled subtrees survive a rescan and restart', () => {
  const files = ['D:/Music/Live/track','D:/single']
  const tracks = [...files,'D:/Music/song','D:/Music/Lively/song'].map(path => ({path}))
  const lib = restoreLibrary({ ...empty, files, tracks, folders:['D:/Music', 'd:\\music\\LIVE\\'] })
  assert.ok(lib.folders.every(f => f.enabled))
  lib.folders[1].enabled = false
  const active = lib => lib.tracks.map(t => t.path).filter(folderFilter(lib.folders))
  assert.deepEqual(scanPaths(lib), ['D:/Music','D:/single'])
  assert.deepEqual(active(lib), ['D:/single','D:/Music/song','D:/Music/Lively/song'])
  const batch = { folders:['D:/Music'], files:['D:/single'], tracks:[tracks[1]], failed:[], warnings:[] }
  const saved = merge(lib, batch, true)
  const restored = restoreLibrary(JSON.parse(JSON.stringify(saved)))
  assert.deepEqual(active(restored), ['D:/single'])
  assert.deepEqual(restored.folders, lib.folders)
  restored.folders[1].enabled = true
  assert.deepEqual(active(restored), files)
  assert.deepEqual(merge(restored,batch,true,lib.folders).tracks, restored.tracks)
})
test('the closest root wins and disabling every root leaves favorites intact', () => {
  const lib = restoreLibrary({ ...empty, folders:[{path:'D:/a',enabled:false},'D:/a/b'] })
  assert.deepEqual(scanPaths(lib), ['D:/a/b'])
  assert.deepEqual(['D:/a/x','D:/a/b/x','D:/ab/x'].filter(folderFilter(lib.folders)), ['D:/a/b/x','D:/ab/x'])
  lib.folders[1].enabled = false
  assert.deepEqual(scanPaths(lib), [])
  const s = reconcile({...initial,last:'x',favorites:['y','x','gone']}, new Set(), new Set(['x','y']))
  assert.equal(s.last,null)
  assert.deepEqual(s.favorites,['y','x'])
})
test('library changes keep available favorites in order and clear missing playback', () => {
  const s = reconcile({...initial,last:'x',favorites:['z','x','y']},new Set(['y','z']))
  assert.equal(s.last,null)
  assert.deepEqual(s.favorites,['z','y'])
  assert.deepEqual(reconcile(s,new Set()),initial)
})
test('repeat one is automatic only, list wraps, shuffle skips current', () => {
  const q=['a','b','c']
  assert.equal(adjacent(q,'a','one',1,true),'a')
  assert.equal(adjacent(q,'a','one',1,false),'b')
  assert.equal(adjacent(q,'c','list',1,true),'a')
  assert.equal(adjacent(q,'a','list',-1,false),'c')
  assert.notEqual(adjacent(q,'a','shuffle',1,true),'a')
  assert.equal(adjacent([],null,'list',1,true),undefined)
})

test('audio and global shortcut defaults migrate old and partial sessions', () => {
  const legacy = restoreSession({volume:.4})
  assert.equal(legacy.volume,.4)
  assert.equal(legacy.globalHotkeys,true)
  assert.equal(legacy.captureMediaKeys,true)
  assert.deepEqual(legacy.hotkeyAliases,{})
  assert.deepEqual(legacy.hotkeys,{toggle:'Ctrl+Alt+Space',prev:'Ctrl+Alt+Left',next:'Ctrl+Alt+Right',volUp:'',volDown:'',mute:'',show:''})
  assert.deepEqual([legacy.outputMode,legacy.outputDevice,legacy.outputPlugin],['shared','',''])
  const saved = restoreSession({hotkeys:{toggle:''},captureMediaKeys:false,outputMode:'exclusive'})
  assert.equal(saved.hotkeys.toggle,'')
  assert.equal(saved.hotkeys.prev,legacy.hotkeys.prev)
  assert.equal(saved.captureMediaKeys,true)
  assert.deepEqual(restoreSession({hotkeyAliases:{mute:'Fn+F10'}}).hotkeyAliases,{mute:'Fn+F10'})
  assert.equal(saved.outputMode,'exclusive')
})
test('recording normalizes modifiers, media keys and virtual keys', () => {
  assert.equal(shortcut({keyCode:32}),'')
  assert.equal(shortcut({ctrlKey:true,keyCode:17}),'')
  assert.equal(shortcut({ctrlKey:true,altKey:true,keyCode:39}),'Ctrl+Alt+Right')
  assert.equal(shortcut({metaKey:true,shiftKey:true,keyCode:112}),'Shift+Win+F1')
  assert.equal(shortcut({key:'MediaTrackPrevious',keyCode:0}),'MediaTrackPrevious')
  assert.equal(shortcut({keyCode:178}),'MediaStop')
  assert.equal(shortcutLabel(shortcut({ctrlKey:true,keyCode:46})),'Ctrl + Delete')
  assert.equal(shortcutLabel('MediaPlayPause'),'多媒体键')
  assert.equal(shortcutLabel('Ctrl+MediaTrackPrevious'),'Ctrl + 多媒体键')
  assert.equal(shortcutLabel('Ctrl+Alt+Space'),'Ctrl + Alt + 空格')
  assert.equal(shortcutLabel('Ctrl+Right'),'Ctrl + →')
  assert.equal(shortcutLabel(shortcut({ctrlKey:true,keyCode:175})),'Ctrl + 多媒体键')
  assert.equal(shortcut({key:'AudioVolumeMute',keyCode:0}),'VolumeMute')
  assert.equal(shortcut({keyCode:174}),'VolumeDown')
  for (const key of ['MediaPlayPause','MediaTrackNext','MediaTrackPrevious','MediaStop','VolumeMute','VolumeUp','VolumeDown','VK175']) {
    assert.equal(shortcutLabel(key),'多媒体键')
    assert.equal(shortcutLabel(key,'Fn+F10'),'Fn+F10')
  }
  assert.equal(shortcutLabel('Ctrl+VK175','Fn+F10'),'Ctrl + Fn+F10')
  assert.equal(shortcutLabel('Shift+Win+Down','Fn+F10'),'Shift + Win + ↓')
  assert.equal(shortcutLabel('Alt+Left'),'Alt + ←')
  assert.equal(shortcutLabel('Ctrl+Up'),'Ctrl + ↑')
  assert.equal(shortcutLabel(''),'')
})
