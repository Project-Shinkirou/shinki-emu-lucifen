// SPDX-License-Identifier: MIT OR Apache-2.0
// All engine code runs in this Worker. Use FileReaderSync for immutable files;
// only the game's writable save area is materialized in MEMFS.
export function open(module, query, host) {
  const m = module.instance(), fs = m.FS
  if (m.activeSession) throw Error('Session already open')
  // Keep selected files and writable overlays scoped to one session, even
  // when a host reuses the same Emscripten instance after a failed open.
  fs.mkdirTree('/game')
  fs.mount(fs.filesystems.MEMFS, {}, '/game')
  const release = () => fs.unmount('/game')
  try {
    return start(module, host, m, fs, release)
  } catch (error) {
    release()
    throw error
  }
}

function start(module, host, m, fs, release) {
  const path = name => {
    if (name.includes('\\') || name.split('/').some(s => !s || s === '.' || s === '..'))
      throw Error('Invalid file name')
    const p = '/game/' + name
    fs.mkdirTree(p.slice(0, p.lastIndexOf('/')))
    return p
  }
  const saveDirs = ['.shinki/lucifen/saves', 'SAVEDATA']
  const writable = name => saveDirs.some(dir => name.startsWith(dir+'/')) ||
    /^(USER\.CFG|APP_CFG\.DAT|shinkiemu-(tob-)?slot-\d+-\d+\.sav)$/i.test(name)
  host.paths.forEach((name, i) => {
    if (writable(name) || name.startsWith('.shinki/')) return
    const file = host.files[i]
    const node = fs.create(path(name), 0o444)
    node.usedBytes = file.size
    node.stream_ops = {...node.stream_ops,
      read(stream, dst, at, count, position) {
        if (position >= file.size) return 0
        const length = Math.min(file.size - position, count)
        return host.readAt(i, position, dst.subarray(at, at+length))
      }
    }
  })
  const prior = new Map()
  for (const [name,bytes] of host.saves) {
    if (!writable(name)) continue
    fs.writeFile(path(name),bytes)
    prior.set(name,bytes)
  }
  const sync = () => {
    for (const dir of ['', ...saveDirs]) {
      if (dir && !fs.analyzePath('/game/'+dir).exists) continue
      for (const entry of fs.readdir('/game/'+dir)) {
        if (entry.startsWith('.')) continue
        const name = dir ? dir+'/'+entry : entry
        if (!writable(name) || !fs.isFile(fs.stat(path(name)).mode)) continue
        const data = fs.readFile(path(name)), old = prior.get(name)
        if (old && old.length === data.length && data.every((b,i)=>b===old[i])) continue
        host.write(name,data)
        prior.set(name,data)
      }
    }
  }
  m.audioOffset = 0
  m.audioRate = host.sampleRate || 48000
  return module.openSession(host, {
    flush() {
      try { sync() }
      finally { if (!m.activeSession) release() }
    },
    periodic: true,
    boolSettings: ['caption_overlay'],
  })
}
