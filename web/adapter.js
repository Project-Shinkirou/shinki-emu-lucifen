// SPDX-License-Identifier: MIT OR Apache-2.0
export function open(module, query, host) {
  const audio = host.audioClock === 1 && host.sampleRate === 48000
  // Manager 0.6.3 sends serialized entries instead of a Map.
  if (Array.isArray(host.saves)) host = {...host, saves: new Map(host.saves)}
  const session = module.openPortableSession(host, {
    userFiles: ['.shinki/lucifen/', 'SAVEDATA/', 'USER.CFG', 'APP_CFG.DAT'],
    boolSettings: ['caption_overlay'],
    audio,
  })
  if (!audio) Object.assign(module.instance(), {legacyRate: host.sampleRate || 48000, audioOffset: 0})
  return session
}
