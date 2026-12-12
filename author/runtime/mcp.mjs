// The server only exposes film operations. No arbitrary command lines or client-provided output paths.
import { mkdtempSync, realpathSync, readFileSync, rmSync, statSync } from 'node:fs'
import { resolve, join } from 'node:path'
import { tmpdir } from 'node:os'
import { inside, check } from './files.mjs'
const serverInfo = { name: 'studio', version: process.env.STUDIO_VERSION }
const capabilities = { tools: { listChanged: false } }
const current = '2026-07-28'
const legacy = ['2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05']
const supportedVersions = [current, ...legacy]
const key = 'io.modelcontextprotocol/'
const string = { type: 'string', minLength: 1, maxLength: 2048 }
const edits = {
  retime: { ...string, description: 'One cue override in a trusted film, for example send.press=3.5' },
  aspect: { type: 'string', enum: ['portrait', 'landscape', 'square'] },
  variant: string,
}
const source = { path: string, ...edits }
const scope = { ...source, scene: string }
const frame = { ...scope, frame: { type: 'integer', minimum: 0 }, mark: string }
const actions = [
  ['inspect', 'Read film timing, dependencies and scene marks.', source],
  [
    'review',
    'Review a film or scene. Return diagnostics and an annotated PNG.',
    { ...scope, limit: { type: 'integer', minimum: 1, maximum: 16 } },
  ],
  ['explain', 'Show the active picture and sounds at a frame or mark.', frame],
  ['frame', 'Render the exact frame or mark as an inline PNG.', frame],
  [
    'diff',
    'Compare films by scene, timing and assets. Return paired frames.',
    { before: string, after: string },
  ],
  ['variants', 'Compare wide, macro and orbit cameras in an inline PNG.', { ...scope, mark: string }],
  [
    'ingest',
    'Copy a local capture, still or video into a new film under the project root.',
    { path: string },
  ],
  ['pack', 'Freeze a film and local assets in a new folder under the project root.', source],
  ['export', 'Review, export and verify an MP4 in a fresh folder under the project root.', scope],
  ['draft', 'Render an MP4 in a fresh folder under the project root.', scope],
  ['beats', 'Measure onsets in a local recording.', { path: string }],
  ['sound', 'Measure loudness, peak level, silence and bass energy.', { path: string }],
]
const tools = actions.map(([name, description, properties]) => ({
  name: 'studio_' + name,
  description,
  inputSchema: {
    type: 'object',
    properties,
    required: name === 'diff' ? ['before', 'after'] : ['path'],
    additionalProperties: false,
    ...(properties.frame ? { oneOf: [{ required: ['frame'] }, { required: ['mark'] }] } : {}),
  },
}))
function parse(params, root) {
  const tool = tools.find((t) => t.name === params?.name)
  check(tool, 'Unknown Studio tool')
  const { properties, required } = tool.inputSchema
  const args = params.arguments
  check(
    args &&
      typeof args === 'object' &&
      !Array.isArray(args) &&
      required.every((k) => Object.hasOwn(args, k)),
    'Missing tool arguments',
  )
  for (const [k, v] of Object.entries(args)) {
    const rule = Object.hasOwn(properties, k) ? properties[k] : null
    check(
      rule &&
        (rule.type === 'string'
          ? typeof v === 'string' &&
            v.trim() &&
            v.length <= (rule.maxLength ?? 2048) &&
            (!rule.enum || rule.enum.includes(v))
          : Number.isSafeInteger(v) && v >= rule.minimum && v <= (rule.maximum ?? 1_000_000_000)),
      'Invalid argument ' + k,
    )
    if (['path', 'before', 'after'].includes(k)) {
      args[k] = resolve(root, v)
      inside(root, args[k])
      check(statSync(args[k]).isFile(), 'Expected a file')
    }
  }
  if (properties.frame)
    check((args.frame != null) !== (args.mark != null), 'Specify exactly one frame or mark')
  if (args.retime) args.retime = [args.retime]
  return { ...args, action: tool.name.slice(7) }
}
function toolError(error) {
  return {
    isError: true,
    content: [
      {
        type: 'text',
        text: JSON.stringify({
          code: error.code ?? 'invalid_request',
          message: error.message,
          diagnostics: error.diagnostics?.slice(0, 20),
          choices: error.choices,
        }),
      },
    ],
  }
}
async function call(params, ctx) {
  const { root, session, execute, allow_scripts, run } = ctx
  const req = parse(params, root)
  const temp = mkdtempSync(join(session, 'request-'))
  let delivery
  try {
    const img = ['review', 'frame', 'diff', 'variants'].includes(req.action)
    if (img) req.out = join(temp, 'sheet.png')
    if (req.action === 'variants') req.camera = ['wide', 'macro', 'orbit']
    if (req.action === 'frame') req.action = 'export'
    else if (['draft', 'export', 'pack', 'ingest'].includes(req.action)) {
      delivery = mkdtempSync(join(root, 'studio-' + req.action + '-'))
      req.out = join(
        delivery,
        { pack: 'pack', ingest: 'project', export: 'film.mp4', draft: 'draft.mp4' }[req.action],
      )
      req.strict = req.action === 'export'
    }
    const result = await execute({
      ...req,
      root,
      cache: join(session, 'cache'),
      allow_scripts,
      limit: req.limit ?? 6,
      quiet: true,
    })
    if (img) delete result.output
    const text = JSON.stringify(result)
    check(text.length <= 256 * 1024, 'Result exceeds budget. Select one scene or request fewer samples.')
    const content = [{ type: 'text', text }]
    if (img) {
      const path = join(temp, 'inline.png')
      await run('ffmpeg', [
        '-v',
        'error',
        '-i',
        req.out,
        '-vf',
        "scale=w='min(iw,1600)':h='min(ih,1600)':force_original_aspect_ratio=decrease",
        '-frames:v',
        '1',
        path,
      ])
      content.push({ type: 'image', mimeType: 'image/png', data: readFileSync(path).toString('base64') })
    }
    return { content, structuredContent: result }
  } catch (e) {
    if (delivery) rmSync(delivery, { force: true, recursive: true })
    return toolError(e)
  } finally {
    rmSync(temp, { force: true, recursive: true })
  }
}
const send = (payload) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', ...payload }) + '\n')
async function handle(request, ctx) {
  const { id, method, params } = request ?? {}
  const error = (code, message, data) => send({ id: id ?? null, error: { code, message, data } })
  if (
    request?.jsonrpc !== '2.0' ||
    typeof method !== 'string' ||
    (id !== undefined && !['number', 'string'].includes(typeof id))
  )
    return error(-32600, 'Invalid request')
  if (id === undefined) return
  const version = params?._meta?.[key + 'protocolVersion']
  const result = (value) => send({ id, result: value })
  if (version !== undefined && version !== current)
    return error(-32022, 'Unsupported protocol version', {
      supported: supportedVersions,
      requested: version,
    })
  if (method === 'initialize') {
    if (typeof params?.protocolVersion !== 'string') return error(-32602, 'Missing protocolVersion')
    ctx.legacy = true
    return result({
      serverInfo,
      capabilities,
      protocolVersion: legacy.includes(params.protocolVersion) ? params.protocolVersion : legacy[0],
    })
  }
  if (method === 'server/discover')
    return result({ supportedVersions, capabilities, _meta: { [key + 'serverInfo']: serverInfo } })
  if (!ctx.legacy && !version)
    return error(-32602, 'Initialize the session or supply protocol version metadata')
  switch (method) {
    case 'ping':
      return result({})
    case 'tools/list':
      return result({ tools })
    case 'tools/call': {
      try {
        return result(await call(params, ctx))
      } catch (e) {
        return error(-32602, e.message)
      }
    }
    default:
      return error(-32601, 'Method not found')
  }
}
export async function serve(req, { execute, run }) {
  const root = realpathSync(req.root)
  check(statSync(root).isDirectory(), 'MCP root must be a directory')
  const session = mkdtempSync(join(tmpdir(), 'studio-mcp-'))
  const ctx = { root, session, allow_scripts: req.allow_scripts, execute, run }
  let buffer = '',
    overflow = false
  process.stdin.setEncoding('utf8')
  try {
    for await (const chunk of process.stdin) {
      const lines = chunk.split('\n')
      for (const [i, part] of lines.entries()) {
        if (!overflow) buffer += part
        overflow ||= buffer.length > 1024 * 1024
        if (i === lines.length - 1) break
        try {
          if (overflow) send({ id: null, error: { code: -32600, message: 'Request larger than 1 MiB' } })
          else await handle(JSON.parse(buffer), ctx)
        } catch {
          send({ id: null, error: { code: -32700, message: 'Parse error' } })
        }
        buffer = ''
        overflow = false
      }
    }
  } finally {
    rmSync(session, { force: true, recursive: true })
  }
}
