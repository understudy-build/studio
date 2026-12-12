import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { writeFileSync, symlinkSync, realpathSync } from 'node:fs'
import { join } from 'node:path'
import { project, binary } from './cli.mjs'
function session(cwd, requests) {
  const { messages, allowScripts = false } = Array.isArray(requests) ? { messages: requests } : requests
  const input =
    messages.map((request, i) => JSON.stringify({ id: i, jsonrpc: '2.0', ...request })).join('\n') + '\n'
  return execFileSync(binary, ['mcp', '--root', cwd, ...(allowScripts ? ['--allow-scripts'] : [])], {
    input,
    encoding: 'utf8',
    timeout: 30000,
    maxBuffer: 8e6,
  })
    .trim()
    .split('\n')
    .map(JSON.parse)
}
const call = (name, args) => ({
  method: 'tools/call',
  params: { name: 'studio_' + name, arguments: args },
})
const hello = {
  method: 'initialize',
  params: {
    protocolVersion: '2025-11-25',
    clientInfo: { name: 'editor', version: '1' },
    capabilities: {},
  },
}
test('An MCP client can request evidence without shell access', (t) => {
  const { cwd } = project(t)
  const responses = session(cwd, [
    hello,
    { method: 'notifications/initialized', id: undefined },
    { method: 'tools/list' },
    call('explain', { path: 'stage.json', frame: 10 }),
    call('review', { path: 'stage.json', limit: 2 }),
    call('frame', { path: 'stage.json', frame: 2 }),
  ])
  assert.equal(responses[0].result.protocolVersion, '2025-11-25')
  assert.ok(responses[1].result.tools.some((x) => x.name === 'studio_frame'))
  assert.equal(responses[2].result.structuredContent.frame, 10)
  for (const item of responses.slice(3))
    assert.equal(Buffer.from(item.result.content[1].data, 'base64').subarray(1, 4).toString(), 'PNG')
})
test('MCP rejects executable code by default, unknown args and assets escaping the root', (t) => {
  const { cwd, write, scene } = project(t)
  writeFileSync(join(cwd, 'script.mjs'), 'throw new Error("should not execute")')
  symlinkSync(binary, join(cwd, 'link.png'))
  write('scene.json', {
    ...scene,
    surfaces: [{ name: 'bad', textures: [{ src: 'link.png' }], size: [1, 1], position: [0, 0, 0] }],
  })
  const results = session(cwd, [
    hello,
    call('inspect', { path: 'script.mjs' }),
    call('inspect', { path: 'scene.json' }),
    call('review', { path: 'stage.json', out: 'file.png' }),
    call('inspect', { path: 'stage.json' }),
  ])
  assert.match(results[1].result.content[0].text, /untrusted_script/)
  assert.match(results[2].result.content[0].text, /outside_root/)
  assert.equal(results[3].error.code, -32602)
  assert.equal(results[4].result.structuredContent.frames, 48)
})
test('Stateless discovery lists supported protocol versions and rejects an unknown version', (t) => {
  const { cwd } = project(t)
  const modern = (v) => ({
    method: 'server/discover',
    params: {
      _meta: {
        'io.modelcontextprotocol/protocolVersion': v,
        'io.modelcontextprotocol/clientInfo': { name: 'editor', version: '1' },
        'io.modelcontextprotocol/clientCapabilities': {},
      },
    },
  })
  const [yes, no] = session(cwd, [modern('2026-07-28'), modern('1900-01-01')])
  assert.ok(yes.result.supportedVersions.includes('2026-07-28'))
  assert.equal(no.error.code, -32022)
})

test('MCP edits trusted cues without replacing the original and produces an independently verifiable delivery', (t) => {
  const { cwd, studio, count } = project(t)
  studio('init')
  const args = { path: 'technical.ts', retime: 'send.press=3.5' }
  const [, probe, packed, original, movie] = session(cwd, {
    allowScripts: true,
    messages: [
      hello,
      call('explain', { ...args, mark: 'press' }),
      call('pack', args),
      call('inspect', { path: 'technical.ts' }),
      call('export', { path: 'stage.json' }),
    ],
  })
  assert.equal(probe.result.structuredContent.frame, 105)
  const file = packed.result.structuredContent.output
  assert.ok(file.startsWith(realpathSync(cwd) + '/studio-pack-'))
  assert.equal(JSON.parse(studio('inspect', file, '--json')).scenes[0].marks.press, 105)
  assert.equal(original.result.structuredContent.scenes[0].marks.press, 90)
  assert.equal(movie.result.structuredContent.qc.passed, true)
  assert.equal(count(movie.result.structuredContent.output), 48)
})
