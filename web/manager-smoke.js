async encoded => {
  const {local} = await import('./catalog.js')
  const {state} = await import('./storage.js')
  const plugin = 'shinki.emu.lucifen'
  await window.shinki('refresh')
  await window.shinki('install', JSON.stringify([plugin, local]))
  const core = new Map(await state('cores-v4-layout1')).get(plugin)
  if (!core || core.source !== local) throw Error('Local ZIP installation failed')
  const bytes = Uint8Array.from(atob(encoded), x => x.charCodeAt(0))
  const file = new File([bytes], 'ScRiPt.LpK')
  const results = [['installed', core.entry.sha256]]
  for (let run = 0; run < 2; run++) {
    const worker = new Worker('./worker.js', {type: 'module'})
    const channel = new MessageChannel()
    const canvas = new OffscreenCanvas(200, 100)
    let timer
    try {
      await new Promise((resolve, reject) => {
        timer = setTimeout(() => reject(Error('Worker timeout ' + JSON.stringify(results))), 15000)
        worker.onerror = e => reject(Error(e.message))
        channel.port1.onmessage = ({data}) => {
          if (data.length !== 1024 || !data.every(Number.isFinite))
            return reject(Error('Invalid stereo PCM'))
          results.push(['pcm', data.length, Math.max(...data.map(Math.abs))])
          worker.postMessage({type: 'close'})
        }
        worker.onmessage = ({data}) => {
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
          if (data.type === 'closed') resolve()
        }
        worker.postMessage({
          ...core, type: 'start', canvas, width: 200, height: 100,
          display: {period: 0, passes: []}, files: [file], paths: [file.name],
          saves: [], audioPort: channel.port2, sampleRate: 48000,
        }, [canvas, channel.port2])
      })
    } finally {
      clearTimeout(timer)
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
        canvas: new OffscreenCanvas(2, 1), settings: {}, sampleRate: 44100,
        files: [file], paths: [file.name], saves: run === 2 ? writes : [],
        readAt(id, pos, dst) {
          dst.set(bytes.subarray(pos, pos + dst.length))
          return dst.length
        },
        write(name, data) { writes.set(name, data) },
      })
      try {
        if (runtime.audioOffset !== 0 ||
            runtime.FS.analyzePath('/game/' + marker).exists !== (run === 2))
          throw Error('Leaked previous session state')
        if (run === 2 && runtime.FS.readFile('/game/' + marker).join() !== '11,42')
          throw Error('Overlay reload failed')
        session.step(performance.now())
        for (const kind of [2, 3, 4, 5]) session.input(kind, 1, 0, kind > 3 ? 13 : 0)
        if (sent.splice(0).join() !== '2,3,4,5') throw Error('Missing bridge input')
        if (typeof await session.invoke('can_save', {}) !== 'boolean')
          throw Error('Invalid can_save reply')
        module.renderAudio(new Float32Array(256))
        if (!run) {
          runtime.FS.mkdirTree('/game/SAVEDATA')
          runtime.FS.writeFile('/game/' + marker, new Uint8Array([11, 42]))
        }
      } finally {
        session.free()
      }
      if (writes.get(marker)?.join() !== '11,42') throw Error('Overlay flush failed')
    }
  }
  const script = 'onmessage = e => (' + checkInstance.toString() +
    ')(e.data).then(() => postMessage({ok:true}), error => postMessage({error:String(error)}))'
  const url = URL.createObjectURL(new Blob([script], {type: 'text/javascript'}))
  const check = new Worker(url, {type: 'module'})
  try {
    await new Promise((resolve, reject) => {
      check.onerror = e => reject(Error(e.message))
      check.onmessage = ({data}) => {
        if (data.error) reject(Error(data.error))
        if (data.ok) resolve()
      }
      check.postMessage({core, bytes, file, loader: new URL('./core-loader.js', location.href).href})
    })
  } finally {
    check.terminate()
    URL.revokeObjectURL(url)
  }
  results.push(['instance', 'v4 accepted', 'v3 rejected', 'pointer and key bridge', 'can_save boolean', 'overlay isolated and restored'])
  // Exercise the browser player as well as the raw Worker message checks.
  const {play, sessionAction} = await import('./player.js')
  const saves = new Map()
  const storage = {saves, persist(path, data) {
    if (data) saves.set(path, data)
    else saves.delete(path)
  }}
  for (let run = 0; run < 2; run++) {
    const events = []
    await play(core, [{file, path: file.name}], storage, null, {silent: false}, event => {
      events.push(event)
      if (event === 'started') {
        const canvas = document.getElementById('screen')
        for (const type of ['keydown', 'keyup'])
          canvas.dispatchEvent(new KeyboardEvent(type, {key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true}))
        setTimeout(() => sessionAction('leave'), 250)
      }
    })
    if (events.join() !== 'started,closed') throw Error('Player lifecycle ' + events)
    results.push(['player', ...events])
  }
  return results
}
