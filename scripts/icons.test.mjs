import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { crc32, inflateSync } from 'node:zlib'

const read = file => readFileSync(new URL('../src-tauri/icons/'+file,import.meta.url))
function checkPng(bytes,n) {
  assert.equal(bytes.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
  assert.equal(bytes.readUInt32BE(16),n)
  assert.equal(bytes.readUInt32BE(20),n)
  assert.equal(bytes[25],6)
  let pos = 8
  const chunks = []
  while (pos < bytes.length) {
    const end = pos+8+bytes.readUInt32BE(pos)
    assert.equal(crc32(bytes.subarray(pos+4,end)),bytes.readUInt32BE(end))
    if (bytes.toString('ascii',pos+4,pos+8)==='IDAT') chunks.push(bytes.subarray(pos+8,end))
    pos = end+4
  }
  const pixels = inflateSync(Buffer.concat(chunks))
  const stride = 4*n+1
  assert.equal(pixels.length, stride*n)
  const alpha = (x,y) => pixels[y*stride+4*x+4]
  let width = 0, partial = 0
  for (let y=0;y<n;y++) {
    assert.equal(pixels[y*stride],0) // generator uses unfiltered scanlines
    width += alpha(y,n/2)/255
    for (let x=0;x<n;x++) {
      const a = alpha(x,y)
      assert.equal(a,alpha(n-1-x,y))
      assert.equal(a,alpha(y,x))
      if (x+1 <= .05*n || (x+1 <= .1*n && y+1 <= .1*n)) assert.equal(a,0)
      if (Math.max(Math.abs(x+.5-n/2),Math.abs(y+.5-n/2)) < .33*n) assert.equal(a,255)
      if (a>0 && a<255) {
        const red = pixels[y*stride+4*x+1]
        assert.ok(red>160 && red<250, `unexpected rim color at ${n}px (${x},${y})`)
        partial++
      }
    }
  }
  assert.ok(partial>0)
  assert.ok(Math.abs(width-.9*n)<.05)
}
test('PNG sizes, alpha, chunk checksums and deflated pixels', () => {
  for (const [file,n] of [['32x32',32],['128x128',128],['128x128@2x',256],['icon',512]])
    checkPng(read(file+'.png'),n)
})
test('Windows icon directory and all embedded PNG images', () => {
  const ico = read('icon.ico')
  assert.equal(ico.readUInt16LE(2),1)
  assert.equal(ico.readUInt16LE(4),7)
  for (let i=0; i<7; i++) {
    const p=6+i*16, start=ico.readUInt32LE(p+12), length=ico.readUInt32LE(p+8)
    const n = [16,24,32,48,64,128,256][i]
    assert.equal(ico[p] || 256,n)
    assert.equal(ico[p+1] || 256,n)
    assert.equal(ico.readUInt16LE(p+6),32)
    checkPng(ico.subarray(start,start+length),n)
  }
})
