async encoded => {
  // Bound each asynchronous handoff. Preserve the original error on rejection.
  async function within(stage, action, ms = 15000) {
    console.info('[lucifen] begin', stage)
    let timer
    try {
      const result = await Promise.race([
        action(),
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(Error(stage + ' timed out after ' + ms + 'ms')), ms)
        }),
      ])
      console.info('[lucifen] complete', stage)
      return result
    } catch (error) {
      console.error('[lucifen]', stage, String(error))
      throw error
    } finally {
      clearTimeout(timer)
    }
  }
  const {local} = await import('./catalog.js')
  const {state} = await import('./storage.js')
  const plugin = 'shinki.emu.lucifen'
  await within('catalog refresh', () => window.shinki('refresh'))
  await within('ZIP installation', () => window.shinki('install', JSON.stringify([plugin, local])), 30000)
  const core = new Map(await state('cores-v4-layout2')).get(plugin)
  if (!core || core.source !== local) throw Error('Local ZIP installation failed')
  const bytes = Uint8Array.from(atob(encoded), x => x.charCodeAt(0))
  const file = new File([bytes], 'ScRiPt.LpK')
  const results = [['installed', core.entry.sha256]]
  for (let run = 0; run < 2; run++) {
    const worker = new Worker('./worker.js', {type: 'module'})
    const channel = new MessageChannel()
    let receivedPCM = false
    const canvas = new OffscreenCanvas(200, 100)
    try {
      await within(`Worker ${run + 1}`, () => new Promise((resolve, reject) => {
        worker.onerror = e => reject(Error(e.message || 'Worker script failed'))
        worker.onmessageerror = () => reject(Error('Invalid Worker reply'))
        channel.port1.onmessage = ({data}) => {
          const pcm = data.chunk ?? data
          if (data.chunk) channel.port1.postMessage({type: 'played', epoch: data.epoch, played: data.frames})
          if (pcm.length !== 1024 || !pcm.every(Number.isFinite))
            return reject(Error('Invalid stereo PCM'))
          receivedPCM = true
          results.push(['pcm', pcm.length, Math.max(...pcm.map(Math.abs))])
          worker.postMessage({type: 'close'})
        }
        worker.onmessage = ({data}) => {
          console.info('[lucifen] Worker', run + 1, data.type, data.message || '')
          results.push([data.type, data.message || data.methods])
          if (data.type === 'error') reject(Error(data.message))
          if (data.type === 'started') {
            for (const kind of [2, 3, 4, 5])
              worker.postMessage({type: 'input', kind, code: kind > 3 ? 13 : 0, x: 15, y: 25})
            worker.postMessage({type: 'menu'})
          }
          if (data.type === 'menu') {
            const rgba = [...data.data.slice(0, 4)]
            results.push(['rgba', ...rgba])
            if (rgba.join() !== '64,128,192,255') return reject(Error('Unexpected frame ' + rgba))
            worker.postMessage({type: 'pause', mask: 0})
            channel.port1.postMessage(512)
          }
          if (data.type === 'closed') {
            if (!receivedPCM) return reject(Error('Worker closed before PCM delivery'))
            resolve()
          }
        }
        worker.postMessage({
          ...core, type: 'start', canvas, width: 200, height: 100,
          display: {period: 0, passes: []}, files: [file], paths: [file.name],
          saves: [], audioPort: channel.port2, sampleRate: 48000,
        }, [canvas, channel.port2])
      }))
    } finally {
      worker.terminate()
      channel.port1.close()
    }
  }
  // Reuse a single instance too. The normal player creates fresh Workers.
  async function checkInstance({core, bytes, file, loader}) {
    const {instantiate} = await import(loader)
    const {module, adapter, query} = await instantiate(core)
    const runtime = module.instance()
    const slot = runtime._malloc(4)
    try {
      const pointer = () => new DataView(runtime.HEAPU8.buffer).getUint32(slot, true)
      if (query(4, slot) !== 0 || !pointer() ||
          new DataView(runtime.HEAPU8.buffer).getUint32(pointer() + 4, true) !== 4)
        throw Error('ABI v4 query failed')
      if (query(3, slot) !== 1 || pointer()) throw Error('Unexpected ABI v3 acceptance')
    } finally {
      runtime._free(slot)
    }
    const sent = []
    const send = runtime._sendKey
    runtime._sendKey = (...args) => {
      sent.push(args[0])
      return send(...args)
    }
    const marker = 'SAVEDATA/probe.bin'
    const writes = new Map()
    for (let run = 0; run < 3; run++) {
      const session = adapter.open(module, query, {
        canvas: new OffscreenCanvas(2, 1), settings: {},
        sampleRate: run ? 48000 : 44100, audioClock: run ? 1 : 0,
        files: [file], paths: [file.name], saves: run === 2 ? writes : [],
        readAt(id, pos, dst) {
          dst.set(bytes.subarray(pos, pos + dst.length))
          return dst.length
        },
        write(name, data) { writes.set(name, data) },
        remove(name) { writes.delete(name) },
      })
      try {
        const heap = new Uint8Array(128)
        const path = new TextEncoder().encode(marker)
        heap.set(path, 16)
        const file = (op, size) => runtime.portable.file(heap, op, 16, path.length, 0, 64, size, 4)
        if (file('read', 2) !== (run === 2 ? 0 : 8))
          throw Error('Leaked previous session state')
        if (run === 2 && heap.slice(64, 66).join() !== '11,42')
          throw Error('Overlay reload failed')
        session.step(performance.now())
        for (const kind of [2, 3, 4, 5]) session.input(kind, 1, 0, kind > 3 ? 13 : 0)
        if (sent.splice(0).join() !== '2,3,4,5') throw Error('Missing bridge input')
        if (typeof await session.invoke('can_save', {}) !== 'boolean')
          throw Error('Invalid can_save reply')
        const out = new Float32Array(256)
        // The 2x1 fixture has already returned. Probe the service separately
        // with a known silent block, without attributing PCM to the script.
        if (run && runtime.portable.audio.write(new Uint8Array(1032), 8, 128))
          throw Error('Queue rejected the service probe')
        const meta = module.renderAudio(out)
        if (run) {
          const queue = runtime.portable.audio
          const progress = () => {
            queue.progress(heap, 0, 8)
            return [0, 8].map(i => Number(new DataView(heap.buffer).getBigUint64(i, true)))
          }
          if (!meta?.frames || progress()[1] !== 0 || progress()[0] > 7168)
            throw Error('Unbounded or premature playback')
          module.acknowledgeAudio(meta.epoch - 1, meta.frames)
          if (progress()[1] !== 0) throw Error('Stale epoch accepted')
          module.acknowledgeAudio(meta.epoch, meta.frames)
          if (progress()[1] !== meta.frames) throw Error('Missing playback feedback')
        }
        if (!run) {
          heap.set([11, 42], 64)
          if (file('write', 2)) throw Error('Overlay update failed')
        }
        if (run === 2 && (file('remove', 0) || file('read', 2) !== 8))
          throw Error('Overlay delete failed')
      } finally {
        session.free()
      }
      if (run === 2 ? writes.has(marker) : writes.get(marker)?.join() !== '11,42') throw Error('Overlay flush failed')
    }
  }
  const script = 'onmessage = e => (' + checkInstance.toString() +
    ')(e.data).then(() => postMessage({ok:true}), error => postMessage({error:String(error)}))'
  const url = URL.createObjectURL(new Blob([script], {type: 'text/javascript'}))
  const check = new Worker(url, {type: 'module'})
  try {
    await within('instance reuse', () => new Promise((resolve, reject) => {
      check.onmessageerror = () => reject(Error('Invalid instance reply'))
      check.onerror = e => reject(Error(e.message))
      check.onmessage = ({data}) => {
        if (data.error) reject(Error(data.error))
        if (data.ok) resolve()
      }
      check.postMessage({core, bytes, file, loader: new URL('./core-loader.js', location.href).href})
    }))
  } finally {
    check.terminate()
    URL.revokeObjectURL(url)
  }
  results.push(['instance', 'v4 accepted', 'v3 rejected', 'pointer and key bridge', 'can_save boolean', 'overlay isolated and restored'])
  // A stalled DevTools worklet target can prevent even the first HTTP
  // request. Check the real audio module in an independent context before
  // entering the player, without changing its audio implementation.
  const audio = new AudioContext()
  try {
    await within('AudioWorklet.addModule(audio-worklet.js)',
      () => audio.audioWorklet.addModule('audio-worklet.js'), 8000)
  } finally {
    // A hung worklet may also block close. Do not mask the original failure.
    audio.close().catch(error => console.warn('[lucifen] audio close', String(error)))
  }
  // Exercise the browser player as well as the raw Worker message checks.
  const {play, sessionAction} = await import('./player.js')
  const saves = new Map()
  const storage = {saves, persist(path, data) {
    if (data) saves.set(path, data)
    else saves.delete(path)
  }}
  for (let run = 0; run < 2; run++) {
    const events = []
    await within(`player ${run + 1}`, () => play(core, [{file, path: file.name}], storage, null, {silent: false}, event => {
      console.info('[lucifen] player', run + 1, event)
      events.push(event)
      if (event === 'started') {
        const canvas = document.getElementById('screen')
        for (const type of ['keydown', 'keyup'])
          canvas.dispatchEvent(new KeyboardEvent(type, {key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true}))
        setTimeout(() => sessionAction('leave'), 250)
      }
    }))
    if (events.join() !== 'started,closed') throw Error('Player lifecycle ' + events)
    results.push(['player', ...events])
  }
  return results
}
