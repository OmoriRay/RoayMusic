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
  assert.equal(inflateSync(Buffer.concat(chunks)).length, (4*n+1)*n)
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
    checkPng(ico.subarray(start,start+length),ico[p] || 256)
  }
})
