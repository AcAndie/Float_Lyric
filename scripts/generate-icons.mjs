import fs from 'fs';
import path from 'path';
import zlib from 'zlib';

// Pure-Node PNG + ICO generator (zero external dependencies)
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) {
      c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

function encodePngRgba(width, height, rgba) {
  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0;
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const compressed = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    sig,
    makeChunk('IHDR', ihdr),
    makeChunk('IDAT', compressed),
    makeChunk('IEND', Buffer.alloc(0)),
  ]);
}

function renderIconRgba(size) {
  const buf = Buffer.alloc(size * size * 4);
  const cx = size / 2;
  const cy = size / 2;
  const radius = size * 0.44;

  const setPixel = (x, y, r, g, b, a) => {
    if (x < 0 || y < 0 || x >= size || y >= size) return;
    const idx = (y * size + x) * 4;
    const srcA = a / 255;
    const dstA = buf[idx + 3] / 255;
    const outA = srcA + dstA * (1 - srcA);
    if (outA <= 0) return;
    buf[idx] = Math.round((r * srcA + buf[idx] * dstA * (1 - srcA)) / outA);
    buf[idx + 1] = Math.round((g * srcA + buf[idx + 1] * dstA * (1 - srcA)) / outA);
    buf[idx + 2] = Math.round((b * srcA + buf[idx + 2] * dstA * (1 - srcA)) / outA);
    buf[idx + 3] = Math.round(outA * 255);
  };

  // Rounded deep-navy aurora disc with glowing teal/cyan music spark motif
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dx = x + 0.5 - cx;
      const dy = y + 0.5 - cy;
      const dist = Math.hypot(dx, dy);

      if (dist <= radius + 1) {
        const edgeAlpha = Math.max(0, Math.min(1, radius + 0.7 - dist));
        const t = (x / size) * 0.55 + (y / size) * 0.45;
        // Deep slate-teal gradient
        const r = Math.round(8 + t * 14);
        const g = Math.round(28 + (1 - t) * 42);
        const b = Math.round(52 + (1 - t) * 58);
        setPixel(x, y, r, g, b, Math.round(edgeAlpha * 245));

        // Soft glowing ring border
        const ringDist = Math.abs(dist - radius * 0.92);
        if (ringDist < size * 0.055) {
          const ringA = (1 - ringDist / (size * 0.055)) * 0.85 * edgeAlpha;
          setPixel(x, y, 94, 234, 212, Math.round(ringA * 255));
        }

        // Inner aurora radial glow
        const gx = x + 0.5 - size * 0.45;
        const gy = y + 0.5 - size * 0.42;
        const gDist = Math.hypot(gx, gy);
        const gNorm = Math.max(0, 1 - gDist / (size * 0.36));
        if (gNorm > 0) {
          setPixel(x, y, 45, 212, 191, Math.round(gNorm * gNorm * 95));
        }
      }

      // Stylized floating music note (white/mint core)
      const nx = (x + 0.5) / size;
      const ny = (y + 0.5) / size;
      // Note head (tilted ellipse near bottom-left)
      const hdx = (nx - 0.43) * 1.05;
      const hdy = (ny - 0.65) * 1.35;
      const inHead = hdx * hdx + hdy * hdy <= 0.011;
      // Stem (vertical bar)
      const inStem = nx >= 0.49 && nx <= 0.565 && ny >= 0.27 && ny <= 0.65;
      // Flag (curved upward-right wave)
      const flagY = 0.29 + Math.pow(Math.max(0, nx - 0.52), 1.3) * 0.85;
      const inFlag = nx >= 0.53 && nx <= 0.72 && Math.abs(ny - flagY) <= 0.045;
      // Tiny glowing spark star near top-left
      const sdx = nx - 0.32;
      const sdy = ny - 0.34;
      const inSpark = Math.hypot(sdx, sdy) < 0.042;

      if (inHead || inStem || inFlag) {
        setPixel(x, y, 240, 253, 250, 255);
      } else if (inSpark) {
        setPixel(x, y, 94, 234, 212, 240);
      }
    }
  }

  return buf;
}

function encodeIco(pngBuffers) {
  const count = pngBuffers.length;
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2); // ICO
  header.writeUInt16LE(count, 4);

  const dirEntries = [];
  let offset = 6 + count * 16;
  for (const { size, buf } of pngBuffers) {
    const entry = Buffer.alloc(16);
    entry[0] = size >= 256 ? 0 : size;
    entry[1] = size >= 256 ? 0 : size;
    entry[2] = 0;
    entry[3] = 0;
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(buf.length, 8);
    entry.writeUInt32LE(offset, 12);
    dirEntries.push(entry);
    offset += buf.length;
  }

  return Buffer.concat([header, ...dirEntries, ...pngBuffers.map((p) => p.buf)]);
}

const outDir = path.resolve('src-tauri/icons');
fs.mkdirSync(outDir, { recursive: true });

const png32 = encodePngRgba(32, 32, renderIconRgba(32));
const png128 = encodePngRgba(128, 128, renderIconRgba(128));
const png256 = encodePngRgba(256, 256, renderIconRgba(256));

fs.writeFileSync(path.join(outDir, '32x32.png'), png32);
fs.writeFileSync(path.join(outDir, '128x128.png'), png128);
fs.writeFileSync(
  path.join(outDir, 'icon.ico'),
  encodeIco([
    { size: 32, buf: png32 },
    { size: 128, buf: png128 },
    { size: 256, buf: png256 },
  ]),
);

console.log('Generated src-tauri/icons/{32x32.png, 128x128.png, icon.ico}');
