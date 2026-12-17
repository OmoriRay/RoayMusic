// Reproducible RGBA icons, with a PNG image at each Windows DPI size.
import { deflateSync, crc32 } from 'node:zlib'
import { writeFileSync } from 'node:fs'

const root = new URL('../src-tauri/icons/', import.meta.url)
const uint = n => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b }
function chunk(name, bytes) {
  const data = Buffer.concat([Buffer.from(name), bytes])
  return Buffer.concat([uint(bytes.length), data, uint(crc32(data))])
}
function icon(n) {
  const row = 4*n+1
  const pixels = Buffer.alloc(n*row)
  const clamp = x => Math.max(0,Math.min(1,x))
  for (let j=0;j<n;j++) for (let i=0;i<n;i++) {
    const x=(i+.5)/n-.5, y=(j+.5)/n-.5
    const d=Math.hypot(Math.max(0,Math.abs(x)-.258),Math.max(0,Math.abs(y)-.258))
    const light=Math.exp(-5*((x+.38)**2+(y+.28)**2))
    const violet=Math.exp(-4*((x-.3)**2+(y-.34)**2))
    const rgb=[34+25*light+152*violet,44+186*light+28*violet,136+112*light+90*violet]
    let ink=0
    for (const [k,h] of [.09,.19,.305,.151,.222].entries()) {
      const dist=Math.hypot(x-(k-2)*.131,Math.max(0,Math.abs(y)-h+.044))
      ink=Math.max(ink,clamp((.044-dist)*n+.5))
    }
    const p=j*row+i*4+1
    rgb.forEach((v,k)=>pixels[p+k]=Math.min(255,v*(1-ink)+255*ink))
    pixels[p+3]=255*clamp((.226-d)*n+.5)
  }
  return Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),
    chunk('IHDR',Buffer.concat([uint(n),uint(n),Buffer.from([8,6,0,0,0])])),
    chunk('IDAT',deflateSync(pixels,{level:9})),chunk('IEND',Buffer.alloc(0))])
}
for (const [file,n] of [['32x32',32],['128x128',128],['128x128@2x',256],['icon',512]])
  writeFileSync(new URL(file+'.png',root),icon(n))
const sizes=[16,24,32,48,64,128,256]
const header=Buffer.alloc(6+16*sizes.length)
header[2]=1
header[4]=sizes.length
let offset=header.length
const entries=sizes.map((n,i)=>{
  const p=6+16*i, bytes=icon(n)
  header[p]=header[p+1]=n%256
  header[p+4]=1
  header[p+6]=32
  header.writeUInt32LE(bytes.length,p+8)
  header.writeUInt32LE(offset,p+12)
  offset+=bytes.length
  return bytes
})
writeFileSync(new URL('icon.ico',root),Buffer.concat([header,...entries]))
