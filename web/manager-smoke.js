async encoded => {
  const {local, latest, install} = await import('./catalog.js')
  const source = {id: local, url: local}
  const entry = (await latest(source)).find(e => e.plugin_id === 'shinki.emu.lucifen')
  const core = await install(source, entry)
  const bytes = Uint8Array.from(atob(encoded), x => x.charCodeAt(0))
  const file = new File([bytes], 'ScRiPt.LpK')
  const results = []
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
  const {instantiate} = await import('./core-loader.js')
  const {module, adapter, query} = await instantiate(core)
  const runtime = module.instance()
  const marker = 'SAVEDATA/probe.bin'
  const writes = new Map()
  for (let run = 0; run < 2; run++) {
    const session = adapter.open(module, query, {
      canvas: new OffscreenCanvas(2, 1), settings: {}, sampleRate: 44100,
      files: [file], paths: [file.name], saves: [],
      readAt(id, pos, dst) {
        dst.set(bytes.subarray(pos, pos + dst.length))
        return dst.length
      },
      write(name, data) { writes.set(name, data) },
    })
    try {
      if (runtime.audioOffset !== 0 || runtime.FS.analyzePath('/game/' + marker).exists)
        throw Error('Leaked previous session state')
      session.step(performance.now())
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
  results.push(['instance', 'reopened', 'overlay isolated'])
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
