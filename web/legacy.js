// Manager 0.6.3 predates worklet feedback. Preserve its pull-only path.
// A clocked session never invokes the legacy callback.
export function renderAudio(chunk) {
  if (runtime?.portable?.audio) return portableRenderAudio(chunk)
  if (!runtime?.legacyRate || !runtime._sessionHandle()) return
  let offset = runtime.audioOffset
  const stride = 48000 / runtime.legacyRate
  const frames = Math.floor(offset + stride * chunk.length / 2)
  const p = runtime._malloc(frames * 8)
  if (!p) throw Error('Audio allocation failed')
  try {
    const code = runtime._shinki_lucifen_pcm(runtime._sessionHandle(), p, frames)
    if (code) throw Error('Audio callback failed ' + code)
    const pcm = new Float32Array(runtime.HEAPU8.buffer, p, frames*2)
    for (let j = 0; j < chunk.length; j += 2) {
      const at = Math.min(frames - 1, Math.floor(offset)) * 2
      chunk[j] = pcm[at]
      chunk[j+1] = pcm[at+1]
      offset += stride
    }
    runtime.audioOffset = offset - frames
  } finally { runtime._free(p) }
}
