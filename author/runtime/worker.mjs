// Persistent warm Node 24 project worker spawned once by the Studio daemon.
// Eliminates per-command V8 boot, runtime extraction, renderer hashing, and repeated ffprobe calls.
import { format } from 'node:util'
import { createInterface } from 'node:readline'
import { execute, setEmitSink } from './project.mjs'

const protocolOut = process.stdout.write.bind(process.stdout)
const origConsoleLog = console.log
const origConsoleError = console.error
console.log = console.error

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity })

for await (const line of rl) {
  if (!line.trim()) continue
  let msg
  try {
    msg = JSON.parse(line)
  } catch {
    continue
  }
  const { id, req, cwd, studio_cache } = msg
  const prevCache = process.env.STUDIO_CACHE
  let stdout = ''
  let stderr = ''
  let code = 0

  const captureErr = (...args) => {
    stderr += format(...args) + '\n'
  }
  console.log = captureErr
  console.error = captureErr
  setEmitSink((chunk) => {
    stdout += chunk
  })
  try {
    if (cwd) process.chdir(cwd)
    if (studio_cache != null) process.env.STUDIO_CACHE = studio_cache
    else delete process.env.STUDIO_CACHE

    const request = req.args ? { ...req, ...req.args } : req
    const result = await execute(request)
    if (request.json) stdout += JSON.stringify({ version: 1, ...result }) + '\n'
    else stdout += JSON.stringify(result, null, 2) + '\n'
    if (request.strict && result.passed === false) code = 1
  } catch (e) {
    const { path, choices, report, diagnostics } = e ?? {}
    const detail = {
      path,
      choices,
      report,
      diagnostics,
      version: 1,
      event: 'error',
      code: e?.code ?? 'invalid_film',
      message: e?.message ?? String(e),
    }
    const request = req?.args ? { ...req, ...req.args } : req
    if (request?.json) stderr += JSON.stringify(detail) + '\n'
    else {
      stderr += 'error: ' + detail.message + '\n'
      for (const d of diagnostics ?? []) {
        stderr +=
          (d.scene ?? 'film') + ' #' + d.absolute_frame + ' ' + d.code + ' ' + d.path + ' ' + d.message + '\n'
      }
    }
    code = 1
  } finally {
    if (prevCache !== undefined) process.env.STUDIO_CACHE = prevCache
    else delete process.env.STUDIO_CACHE
    console.log = origConsoleError
    console.error = origConsoleError
    setEmitSink((chunk) => origConsoleLog(chunk))
  }
  protocolOut(JSON.stringify({ id, code, stdout, stderr }) + '\n')
}
