// Reproducible RGBA icons, with a PNG image at each Windows DPI size.
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { deflateSync, crc32 } from 'node:zlib'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'

const root = new URL('../src-tauri/icons/', import.meta.url)
const uint = n => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b }
function chunk(name, bytes) {
  const data = Buffer.concat([Buffer.from(name), bytes])
  return Buffer.concat([uint(bytes.length), data, uint(crc32(data))])
}
// Decode the original offline using Windows' built-in JPEG codec.
const source = fileURLToPath(new URL('../图片/原图/roaymusic_icon_wave_a.jpg', import.meta.url))
const temp = mkdtempSync(new URL('../.verify-icons-', import.meta.url))
const raw = temp + '/source.bgra'
let bgra
try {
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', `
  $ErrorActionPreference = 'Stop'
  Add-Type -AssemblyName System.Drawing
  $image = [Drawing.Bitmap]::new($env:ICON_SOURCE)
  if ($image.Width -ne 1024 -or $image.Height -ne 1024) { throw 'Expected 1024x1024 Variant A' }
  $data = $image.LockBits([Drawing.Rectangle]::new(0,0,1024,1024), 'ReadOnly', 'Format32bppArgb')
  $bytes = [byte[]]::new(1024*1024*4)
  [Runtime.InteropServices.Marshal]::Copy($data.Scan0,$bytes,0,$bytes.Length)
  $image.UnlockBits($data)
  $image.Dispose()
  [IO.File]::WriteAllBytes($env:ICON_RAW,$bytes)
`], { env: {...process.env, ICON_SOURCE: source, ICON_RAW: raw}, stdio: 'inherit', windowsHide: true })
  bgra = readFileSync(raw)
} finally {
  rmSync(temp, {recursive:true})
}

// Fold the outline into one octant. The measured cubic runs from (393,198.5)
// to the diagonal at (244.25,244.25), with controls (345,198.5), (290,198.5).
const edge = 198.5
function inset(x,y) {
  const u = Math.min(x,1024-x), v = Math.min(y,1024-y)
  const along = Math.max(u,v), depth = Math.min(u,v)
  if (along >= 393) return depth-edge
  if (along < 244.25) return depth-244.25
  let lo = 0, hi = 1
  for (let i=0; i<16; i++) {
    const t = (lo+hi)/2, s = 1-t
    if (393*s**3 + 3*345*s*s*t + 3*290*s*t*t + 244.25*t**3 > along) lo = t
    else hi = t
  }
  return depth-edge-45.75*lo**3
}

// Integrate coverage separately so Lanczos ringing can't create an outer halo.
function alpha(x,y,step) {
  const d = inset(x,y)
  if (d >= step) return 255
  if (d <= -step) return 0
  let count = 0
  for (let j=0;j<32;j++) for (let i=0;i<32;i++) {
    if (inset(x+(i-15.5)*step/32,y+(j-15.5)*step/32) >= 0) count++
  }
  return Math.round(255*count/1024)
}

// Extend clean rim colors across the JPEG matte so even barely covered
// pixels have samples in the positive center of the Lanczos kernel.
for (let y=511;y>=0;y--) for (let x=511;x>=0;x--) {
  if (inset(x+.5,y+.5) >= 1) continue
  for (const i of [x,1023-x]) for (const j of [y,1023-y]) {
    const p = 4*(j*1024+i)
    const next = p + (i<512 ? 4 : -4) + (j<512 ? 4096 : -4096)
    bgra.copyWithin(p,next,next+4)
  }
}

const sinc = x => x === 0 ? 1 : Math.sin(Math.PI*x)/(Math.PI*x)
function icon(n) {
  const row = 4*n+1
  const pixels = Buffer.alloc(n*row)
  const step = (1024-2*edge)/(.9*n)
  const centers = Array.from({length:n}, (_,i) => 512+(i+.5-n/2)*step)
  const taps = centers.map(c => {
    const weights = []
    for (let k=Math.ceil(c-3*step-.5); k<c+3*step-.5; k++) {
      const t = (k+.5-c)/step
      weights.push([k,sinc(t)*sinc(t/3)])
    }
    return weights
  })
  for (let j=0;j<n;j++) for (let i=0;i<n;i++) {
    const p = j*row+i*4+1
    pixels[p+3] = alpha(centers[i],centers[j],step)
    if (!pixels[p+3]) continue
    let r=0, g=0, b=0, total=0
    for (const [y,wy] of taps[j]) for (const [x,wx] of taps[i]) {
      const k = y*1024+x
      const w = wx*wy
      total += w
      r += w*bgra[4*k+2]
      g += w*bgra[4*k+1]
      b += w*bgra[4*k]
    }
    pixels.set(new Uint8ClampedArray([r/total,g/total,b/total]),p)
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
