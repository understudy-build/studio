// Content-addressed media edits, sample-accurate bus mixing and sound analysis.
// Each path goes to execFile as its own argument. Only decoded values enter filters.
import { execFile, spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { copyFile, mkdir, mkdtemp, readFile, rename, rm, stat, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { promisify } from 'node:util'

const run = promisify(execFile)
const RATE = 48000
const MAX_SECONDS = 86400
const BUS = ['music', 'voice', 'effects']

function fail(message) {
  throw Object.assign(new Error(message), { code: 'invalid_media' })
}

function fields(data, { label, keys }) {
  if (!data || typeof data !== 'object' || Array.isArray(data)) fail(`${label} must be an object`)
  for (const key of Object.keys(data)) if (!keys.includes(key)) fail(`unknown ${label} field ${key}`)
}

function number(value, { name, min = 0, max = MAX_SECONDS }) {
  if (!Number.isFinite(value) || value < min || value > max)
    fail(`${name} must be between ${min} and ${max}`)
  return value
}

function source(src, base) {
  if (typeof src !== 'string' || !src.trim() || /[\0\r\n]/.test(src)) fail('expected a local media path')
  return resolve(base, src)
}

const PROBE_CACHE = new Map()

async function probe(path) {
  let cacheKey = null
  if (process.env.STUDIO_WARM_WORKER === '1') {
    try {
      const st = await stat(path)
      cacheKey = `${path}:${st.mtimeMs}:${st.size}`
      const hit = PROBE_CACHE.get(cacheKey)
      if (hit) return hit
    } catch {
      // Let ffprobe surface the missing/unreadable error.
    }
  }
  const { stdout } = await run('ffprobe', [
    '-v',
    'error',
    '-protocol_whitelist',
    'file',
    '-show_entries',
    'stream=codec_type,codec_name,width,height,avg_frame_rate,has_b_frames,time_base,nb_frames,duration,sample_rate,channels,pix_fmt:format=duration',
    '-of',
    'json',
    path,
  ])
  const info = JSON.parse(stdout)
  const audio = info.streams.find((s) => s.codec_type === 'audio')
  const video = info.streams.find((s) => s.codec_type === 'video')
  const result = { audio, video, duration: Number(info.format?.duration) }
  if (cacheKey) {
    if (PROBE_CACHE.size > 256) PROBE_CACHE.clear()
    PROBE_CACHE.set(cacheKey, result)
  }
  return result
}

async function ffmpeg(args, options = {}) {
  return run(
    'ffmpeg',
    ['-hide_banner', '-nostdin', '-nostats', '-y', '-loglevel', 'error', '-xerror', ...args],
    options,
  )
}

// Write beside the destination so even long-running encodes leave the last good file intact.
async function atomic(path, build) {
  const dir = dirname(path)
  await mkdir(dir, { recursive: true })
  const temp = await mkdtemp(join(dir, '.studio-'))
  try {
    const file = join(temp, 'asset' + path.slice(path.lastIndexOf('.')))
    await build(file)
    if (!(await stat(file)).size) fail(`empty output: ${path}`)
    await rename(file, path)
  } finally {
    await rm(temp, { recursive: true, force: true })
  }
  return path
}

async function checksum(path) {
  const hash = createHash('sha256')
  for await (const data of createReadStream(path, { highWaterMark: 1024 * 1024 })) hash.update(data)
  return hash.digest('hex')
}

async function cachedMedia({ cache, files = [], key, ext }, build) {
  const hash = createHash('sha256').update(JSON.stringify(['media-v1', key]))
  for (const file of files) {
    if (!(await stat(file)).isFile()) fail(`expected a media file: ${file}`)
    hash.update(await checksum(file))
  }
  const path = resolve(cache, 'media', hash.digest('hex') + '.' + ext)
  const receipt = path + '.sha256'
  try {
    if ((await readFile(receipt, 'utf8')) === (await checksum(path))) return { path, cached: true }
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
  }
  await atomic(path, build)
  const digest = await checksum(path)
  await atomic(receipt, (file) => writeFile(file, digest))
  return { path, cached: false }
}

async function materialize(options, build) {
  return (await cachedMedia(options, build)).path
}

function speedOf(value = 1) {
  return number(value, { name: 'speed', min: 0.125, max: 8 })
}

function videoEdit(texture, { base, stage }) {
  const { edit } = texture
  fields(edit, { label: 'edit', keys: ['in_sec', 'out_sec', 'speed', 'mask', 'blend'] })
  if (edit.in_sec !== undefined && texture.start_sec) fail('set only one of edit.in_sec and start_sec')
  const start = number(edit.in_sec === undefined ? (texture.start_sec ?? 0) : edit.in_sec, {
    name: 'in_sec',
  })
  const stop = edit.out_sec === undefined ? undefined : number(edit.out_sec, { name: 'out_sec' })
  const speed = speedOf(edit.speed)
  if (stop !== undefined && stop <= start) fail('out_sec must follow in_sec')
  const fps = number(stage.fps ?? 24, { name: 'fps', min: 1, max: 240 })
  if (!Number.isInteger(fps)) fail('fps must be a whole number')
  const span = number(stage.duration_sec, { name: 'duration_sec', min: 0.5 / fps })
  const mask = edit.mask === undefined ? undefined : source(edit.mask, base)
  const blend = edit.blend
  if (blend !== undefined) {
    fields(blend, { label: 'blend', keys: ['src', 'opacity', 'mode'] })
    if (!['normal', 'screen', 'multiply', 'overlay', 'addition'].includes(blend.mode))
      fail('unsupported blend mode')
    if (blend.opacity !== undefined) number(blend.opacity, { name: 'opacity', max: 1 })
  }
  return {
    src: source(texture.src, base),
    start,
    stop,
    speed,
    span,
    fps,
    mask,
    blend: blend && { ...blend, src: source(blend.src, base) },
  }
}

function localInput(path) {
  return ['-protocol_whitelist', 'file', '-i', path]
}

async function renderEdit(edit, file) {
  const { src, start, stop, speed, span, fps, mask, blend } = edit
  const { video, duration } = await probe(src)
  if (!video) fail(`expected a picture stream: ${src}`)
  const end = Number(video.duration) || duration
  if (start >= end || (stop !== undefined && stop > end + 0.0001))
    fail(`requested trim outside ${src} (${end}s)`)
  const clipSeconds = Math.min(span, ((stop ?? end) - start) / speed)
  const frames = Math.round((Number.isFinite(clipSeconds) ? clipSeconds : span) * fps)
  if (frames < 1) fail('video edit spans less than a frame')
  const inputs = localInput(src)
  const trim = 'trim=start=' + start.toFixed(9) + (stop === undefined ? '' : ':end=' + stop.toFixed(9))
  const filters = [
    `[0:v:0]setpts=PTS-STARTPTS,${trim},settb=AVTB,setpts=(PTS-STARTPTS)/${speed},tpad=stop_mode=clone:stop=-1,fps=${fps},trim=end_frame=${frames},format=bgra[base]`,
  ]
  let layer = 'base'
  const scale = `scale=${video.width}:${video.height}:flags=lanczos`
  if (blend) {
    inputs.push(...localInput(blend.src))
    const opacity = blend.opacity ?? 1
    if (blend.mode === 'normal') {
      filters.push(
        `[1:v:0]setpts=PTS-STARTPTS,${scale},format=rgba,colorchannelmixer=aa=${opacity}[tint]`,
        '[base][tint]overlay=format=rgb:alpha=straight:repeatlast=1[blend]',
      )
    } else {
      // The RGB modes change color but preserve the base alpha. Work in planar RGB, not YUV.
      const planes = [0, 1, 2].map((n) => `c${n}_mode=${blend.mode}:c${n}_opacity=${opacity}`).join(':')
      filters.push(
        '[base]format=gbrap[bottom]',
        `[1:v:0]setpts=PTS-STARTPTS,${scale},format=gbrap[top]`,
        `[bottom][top]blend=${planes}:repeatlast=1[blend]`,
      )
    }
    layer = 'blend'
  }
  if (mask) {
    inputs.push(...localInput(mask))
    filters.push(
      `[${layer}]format=bgra,split[rgb][transparent]`,
      '[transparent]alphaextract[alpha]',
      `[${blend ? 2 : 1}:v:0]setpts=PTS-STARTPTS,${scale},format=gray[matte]`,
      '[alpha][matte]blend=all_mode=multiply:repeatlast=1[coverage]',
      '[rgb][coverage]alphamerge[masked]',
    )
    layer = 'masked'
  }
  await ffmpeg([
    ...inputs,
    '-filter_complex',
    filters.join(';'),
    '-map',
    `[${layer}]`,
    '-an',
    '-c:v',
    'ffv1',
    '-pix_fmt',
    'bgra',
    '-fflags',
    '+bitexact',
    '-frames:v',
    String(frames),
    file,
  ])
  if (!(await probe(file)).video) fail(`no selected frames in ${src}`)
}

export async function prepare(stage, { base, cache }) {
  const result = structuredClone(stage)
  const textures = (result.surfaces ?? []).flatMap((s) => s.textures ?? [])
  for (const item of result.overlay ?? []) if (item.type === 'layer') textures.push(item)
  for (const texture of textures) {
    if (texture.edit === undefined) continue
    const edit = videoEdit(texture, { stage, base })
    const files = [edit.src, edit.mask, edit.blend?.src].filter(Boolean)
    const key = [
      edit.start,
      edit.stop,
      edit.speed,
      edit.fps,
      edit.span,
      !!edit.mask,
      edit.blend?.mode,
      edit.blend?.opacity,
    ]
    texture.src = await materialize({ cache, files, key, ext: 'mkv' }, (file) => renderEdit(edit, file))
    delete texture.edit
    delete texture.start_sec
    delete texture.fps
  }
  return result
}

// Render procedural effects once to ordinary PCM, playable by both Rust and FFmpeg.
// Concert pitch with scientific pitch notation, C1 through B7.
function note(kind) {
  const match = /^note:([A-G])(#?)([1-7])$/.exec(kind)
  if (!match) return null
  const semitone = { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 }[match[1]]
  const midi = 12 * (1 + Number(match[3])) + semitone + Number(Boolean(match[2]))
  return 440 * 2 ** ((midi - 69) / 12)
}

function waveform(kind) {
  const pitch = note(kind)
  const seconds = pitch ? 2 : { click: 0.095, shutter: 0.235, chime: 1.04, whoosh: 0.74 }[kind]
  if (typeof seconds !== 'number') fail(`unknown sound effect sfx:${kind}`)
  const length = Math.round(RATE * seconds)
  const pcm = Buffer.alloc(44 + length * 2)
  pcm.write('RIFF', 0)
  pcm.writeUInt32LE(pcm.length - 8, 4)
  pcm.write('WAVEfmt ', 8)
  pcm.writeUInt32LE(16, 16)
  pcm.writeUInt16LE(1, 20)
  pcm.writeUInt16LE(1, 22)
  pcm.writeUInt32LE(RATE, 24)
  pcm.writeUInt32LE(RATE * 2, 28)
  pcm.writeUInt16LE(2, 32)
  pcm.writeUInt16LE(16, 34)
  pcm.write('data', 36)
  pcm.writeUInt32LE(length * 2, 40)
  let seed = 119,
    slow = 0,
    fast = 0
  for (let i = 0; i < length; i++) {
    const t = i / RATE,
      progress = i / length
    const noise = (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2147483648 - 1
    const cycle = t * 2 * Math.PI
    slow += 0.023 * (noise - slow)
    fast += (0.12 + 0.27 * progress) * (noise - fast)
    let sample = 0
    if (pitch) {
      // A soft mallet, short bright attack, long fundamental and quiet octave.
      const phase = cycle * pitch
      sample =
        (1 - Math.exp(-220 * t)) *
        (0.36 * Math.sin(phase) * Math.exp(-2.8 * t) +
          0.13 * Math.sin(phase * 2.002) * Math.exp(-5 * t) +
          0.07 * Math.sin(phase * 4.01) * Math.exp(-12 * t))
    } else if (kind === 'whoosh') sample = 0.84 * (fast - slow) * Math.sin(progress * Math.PI) ** 2
    else if (kind === 'chime')
      sample =
        0.32 * Math.sin(880 * cycle) * Math.exp(-5 * t) +
        0.18 * Math.sin(1320 * cycle) * Math.exp(-7 * t)
    else {
      const bursts = kind === 'click' ? [0, 0.024] : [0, 0.011, 0.078, 0.099, 0.149]
      for (const [j, at] of bursts.entries()) {
        const x = t - at
        if (x < 0) continue
        const pitch = kind === 'click' ? 870 : 345
        sample +=
          Math.min(1, x * 3000) *
          Math.exp(-x * (kind === 'click' ? 151 : 93)) *
          (0.54 * fast + 0.25 * Math.sin(2 * Math.PI * x * (pitch + 171 * j)))
      }
    }
    const edge = Math.min(1, i / 64, (length - i) / 192)
    pcm.writeInt16LE(Math.round(32767 * Math.tanh(sample) * edge), 44 + i * 2)
  }
  return pcm
}

function tempo(speed) {
  const parts = []
  while (speed > 2) {
    parts.push('atempo=2')
    speed /= 2
  }
  while (speed < 0.5) {
    parts.push('atempo=0.5')
    speed *= 2
  }
  if (speed !== 1) parts.push('atempo=' + speed)
  return parts.join(',')
}

export function validateClip(clip, index) {
  const label = `audio[${index}]`
  fields(clip, {
    label,
    keys: [
      'src',
      'at',
      'start_sec',
      'duration_sec',
      'volume',
      'loop',
      'fade_in_sec',
      'fade_out_sec',
      'bus',
      'speed',
    ],
  })
  if (typeof clip.src !== 'string' || !clip.src.trim()) fail(`${label}.src must name a sound`)
  for (const name of ['at', 'start_sec', 'duration_sec', 'volume', 'fade_in_sec', 'fade_out_sec']) {
    if (clip[name] !== undefined) number(clip[name], { name: label + '.' + name })
  }
  if (clip.loop !== undefined && typeof clip.loop !== 'boolean') fail(`${label}.loop must be boolean`)
  if (clip.bus !== undefined && !BUS.includes(clip.bus))
    fail(`${label}.bus must be music, voice or effects`)
  speedOf(clip.speed)
  if (clip.duration_sec === 0) fail(`${label} duration must be positive`)
  if (clip.fade_out_sec && !clip.duration_sec) fail(`${label} fade-out needs a duration`)
  if ((clip.fade_in_sec ?? 0) + (clip.fade_out_sec ?? 0) > clip.duration_sec)
    fail(`${label} fades exceed duration`)
}

export function validateMix(mix = {}) {
  fields(mix, { label: 'mix', keys: [...BUS, 'duck_db', 'lufs'] })
  for (const name of BUS) if (mix[name] !== undefined) number(mix[name], { name, max: 64 })
  if (mix.duck_db !== undefined) number(mix.duck_db, { name: 'duck_db', max: 60 })
  if (mix.lufs !== undefined) number(mix.lufs, { name: 'lufs', min: -70, max: -5 })
}

// Keep ordinary clip sources intact. A stage can be inspected without FFmpeg.
export async function nativeAudio(clips = [], { base, cache }) {
  if (!Array.isArray(clips)) fail('audio must be a list of clips')
  clips.forEach(validateClip)
  const result = []
  for (const clip of clips) {
    const { bus, speed = 1, ...native } = clip
    if (clip.src.startsWith('sfx:')) {
      native.src = await materialize({ cache, key: clip.src, ext: 'wav' }, (file) =>
        writeFile(file, waveform(clip.src.slice(4))),
      )
    }
    if (speed !== 1) {
      const path = source(native.src, base)
      // Isolate both edges before time-stretching, so atempo's overlapping
      // windows cannot pull dialogue from outside the cut. Loops use the
      // entire source and skip the lead-in only on the first repetition.
      const filters = []
      if (clip.loop) {
        if (clip.start_sec) native.start_sec = clip.start_sec / speed
      } else {
        const start = clip.start_sec ?? 0
        const stop =
          clip.duration_sec === undefined ? '' : ':end=' + (start + clip.duration_sec * speed).toFixed(9)
        filters.push('asetpts=N/SR/TB', 'atrim=start=' + start.toFixed(9) + stop, 'asetpts=N/SR/TB')
        delete native.start_sec
      }
      filters.push(tempo(speed))
      native.src = await materialize(
        { cache, key: ['tempo', filters], files: [path], ext: 'wav' },
        async (file) => {
          await ffmpeg([
            ...localInput(path),
            '-map',
            '0:a:0',
            '-af',
            filters.join(','),
            '-ar',
            String(RATE),
            '-c:a',
            'pcm_f32le',
            file,
          ])
          const { duration } = await probe(file)
          if (!(duration > 0)) fail(`no audio in selected interval: ${path}`)
        },
      )
    }
    result.push(native)
  }
  return result
}

const samples = (seconds) => Math.round(seconds * RATE)
const clipFilters = (clip, { start, skip, limit }) => {
  const filters = ['aresample=48000', 'aformat=sample_fmts=fltp:channel_layouts=stereo']
  const trim = samples(clip.start_sec ?? 0)
  if (trim) filters.push('atrim=start_sample=' + trim)
  filters.push('asetpts=N/SR/TB')
  const duration = samples(clip.duration_sec ?? 0)
  const fadeIn = samples(clip.fade_in_sec ?? 0)
  const fadeOut = samples(clip.fade_out_sec ?? 0)
  if (fadeIn) filters.push(`afade=t=in:ns=${fadeIn}`)
  if (fadeOut) filters.push(`afade=t=out:ss=${duration - fadeOut}:ns=${fadeOut}`)
  if (clip.volume !== undefined) filters.push('volume=' + clip.volume)
  filters.push(`atrim=start_sample=${skip}:end_sample=${limit}`, 'asetpts=N/SR/TB')
  if (start > 0) filters.push(`adelay=${start}S:all=1`)
  return filters.join(',')
}

function audioGraph(events, { mix, length }) {
  const labels = { music: [], voice: [], effects: [] }
  const inputs = [],
    chains = []
  const fit = `apad=whole_len=${length},atrim=end_sample=${length}`
  const sum = (streams) => streams.join('') + `amix=inputs=${streams.length}:normalize=0`
  events.forEach(({ clip, bus, ...window }, i) => {
    if (clip.loop) inputs.push('-stream_loop', '-1')
    inputs.push(...localInput(clip.src))
    labels[bus].push(`[c${i}]`)
    chains.push(`[${i}:a:0]${clipFilters(clip, window)}[c${i}]`)
  })
  const buses = BUS.filter((bus) => labels[bus].length)
  for (const bus of buses) {
    chains.push(`${sum(labels[bus])},volume=${mix[bus] ?? 1},${fit}[${bus}]`)
  }
  const channels = buses.map((bus) => '[' + bus + ']')
  if (mix.duck_db && labels.music.length && labels.voice.length) {
    // Mixing a dry copy back caps attenuation. Actual silence releases the compressor.
    const wet = 1 - Math.pow(10, -mix.duck_db / 20)
    chains.push(
      '[voice]asplit[side][narrator]',
      `[music][side]sidechaincompress=threshold=0.002:ratio=18:attack=12:release=200:mix=${wet}[bed]`,
    )
    channels.splice(0, 2, '[bed]', '[narrator]')
  }
  const master = [sum(channels)]
  if (mix.lufs !== undefined) master.push(`loudnorm=I=${mix.lufs}:TP=-2:LRA=11`, 'aresample=48000')
  master.push(fit, 'asetpts=N/SR/TB')
  chains.push(master.join(',') + '[sound]')
  return { inputs, graph: chains.join(';') }
}

function frameCount(stage, fps) {
  return Math.round(Math.fround(Math.fround(stage.duration_sec) * fps))
}

async function partList(film, parts) {
  if (!Array.isArray(parts) || parts.length !== film.scenes.length || !parts.length)
    fail('expected one silent video per scene')
  const fps = number(film.fps, { name: 'fps', min: 1, max: 240 })
  let frames = 0,
    delay = 0,
    format
  const entries = []
  const info = new Map()
  const unique = [...new Set(parts)]
  for (let i = 0; i < unique.length; i += 4) {
    await Promise.all(unique.slice(i, i + 4).map(async (path) => info.set(path, await probe(path))))
  }
  for (const [index, path] of parts.entries()) {
    const { stage, name, range } = film.scenes[index]
    const length = range ? range.to - range.from : frameCount(stage, fps)
    const { video, audio } = info.get(path)
    const frameRate = video?.avg_frame_rate?.split('/').map(Number) ?? []
    if (
      !video ||
      audio ||
      video.codec_name !== 'h264' ||
      stage.fps !== fps ||
      length <= 0 ||
      Number(video.nb_frames) !== length ||
      frameRate[0] !== fps * frameRate[1]
    ) {
      fail(
        `${name} expects ${length} frames of silent H.264 at ${fps} fps, got ${video?.nb_frames ?? 0} frames at ${video?.avg_frame_rate ?? 'unknown'}`,
      )
    }
    const encoding = [video.width, video.height, video.pix_fmt, video.time_base].join('/')
    if (format && encoding !== format)
      fail(`${name} has a different size, pixel format or time base from earlier scenes`)
    format = encoding
    // The concat demuxer treats a newline as a new directive. source() rejects it.
    entries.push("file '" + path.replaceAll("'", "'\\''") + "'")
    // Container durations may be rounded to milliseconds. Tell concat the
    // exact cut and keep one decode clock across short and long GOPs.
    entries.push('duration ' + (length / fps).toFixed(9))
    delay = Math.max(delay, video.has_b_frames ?? 0)
    frames += length
  }
  number(frames / fps, { name: 'film duration' })
  return { frames, delay, list: entries.join('\n') + '\n' }
}

async function cues(windows, { base, cache, output }) {
  const events = []
  for (const { clips, start, end, name } of windows) {
    const native = await nativeAudio(clips, { base, cache })
    for (const [index, clip] of native.entries()) {
      const at = start + samples(clip.at ?? 0)
      if (at >= end) {
        if (name !== undefined) fail(`${name} audio[${index}] starts after the last frame`)
        continue
      }
      const skip = Math.max(0, -at)
      const limit = Math.min(
        end - at,
        clip.duration_sec === undefined ? Infinity : samples(clip.duration_sec),
      )
      if (limit <= skip) continue
      const src = source(clip.src, base)
      if (src === output || source(clips[index].src, base) === output)
        fail('refusing to overwrite an audio source')
      if (clip.start_sec && !clip.loop) {
        const { audio, duration } = await probe(src)
        const length = Number(audio?.duration) || duration
        if (clip.start_sec >= length) fail(`no audio in selected interval: ${src}`)
      }
      events.push({
        clip: { ...clip, src },
        bus: clips[index].bus ?? 'effects',
        start: Math.max(0, at),
        skip,
        limit,
      })
    }
  }
  return events
}

// Keep the full scene clock through fades, ducking and normalization. A range
// cuts the mastered track, so the sound at an edit matches the surrounding film.
export async function mixdown(film, { base, cache, output, offset = 0, tool }) {
  number(offset, { name: 'offset' })
  const mix = film.mix === undefined ? {} : film.mix
  validateMix(mix)
  const fps = number(film.fps, { name: 'fps', min: 1, max: 240 })
  let frames = 0
  const windows = film.scenes.map(({ stage, name }) => {
    const start = samples(frames / fps)
    frames += frameCount(stage, fps)
    return { clips: stage.audio ?? [], start, end: samples(frames / fps), name }
  })
  const length = samples(number(frames / fps, { name: 'film duration' }))
  windows.unshift({ clips: film.audio ?? [], start: -samples(offset), end: length })
  const events = await cues(windows, { base, cache, output: source(output, base) })
  if (!events.length) return null
  const { inputs, graph } = audioGraph(events, { mix, length })
  const files = [...new Set(events.map(({ clip }) => clip.src))]
  // Keep clip order and loop semantics but allow assets to move between projects.
  const sourceIds = new Map(files.map((file, i) => [file, i]))
  const order = events.map(({ clip }) => [sourceIds.get(clip.src), clip.loop ?? false])
  const key = ['mix', tool, graph, order]
  const track = await cachedMedia({ cache, key, files, ext: 'm4a' }, async (file) => {
    await ffmpeg([
      ...inputs,
      '-filter_complex',
      graph,
      '-map',
      '[sound]',
      '-c:a',
      'aac',
      '-b:a',
      '192k',
      file,
    ])
  })
  return { ...track, frames }
}

export async function finish(film, options) {
  const { base, parts, output } = options
  const target = source(output, base)
  if (!/\.mp4$/i.test(target)) fail('film output must be an MP4')
  const paths = parts.map((path) => source(path, base))
  if (paths.includes(target)) fail('refusing to overwrite a source scene')
  const { frames, delay, list } = await partList(film, paths)
  const duration_sec = frames / film.fps
  const score = options.score === undefined ? await mixdown(film, options) : options.score
  await atomic(target, async (file) => {
    if (!score && paths.length === 1) {
      await copyFile(paths[0], file)
    } else {
      const manifest = join(dirname(file), 'parts.ffconcat')
      await writeFile(manifest, list)
      const args = ['-f', 'concat', '-safe', '0', ...localInput(manifest)]
      if (score) args.push(...localInput(score.path))
      args.push('-map', '0:v:0', '-c:v', 'copy')
      if (paths.length > 1 && delay) {
        // A two-frame shot can have no reordered frames even when its H.264
        // profile allows B-frames. A jump in DTS stretches the preceding frame.
        args.push('-bsf:v', `setts=pts=PTS:dts=(N-${delay})/(${film.fps}*TB)`)
      }
      if (score) {
        args.push('-map', '1:a:0')
        if (frames === score.frames) args.push('-c:a', 'copy')
        else {
          const start = film.scenes[0].range?.from ?? 0
          const trim = `atrim=start_sample=${samples(start / film.fps)}:end_sample=${samples((start + frames) / film.fps)}`
          args.push('-af', trim + ',asetpts=PTS-STARTPTS', '-c:a', 'aac', '-b:a', '192k')
        }
      }
      await ffmpeg([...args, '-movflags', '+faststart', file])
    }
    // For a single silent copy, partList already probed paths[0] with identical bytes.
    const check = !score && paths.length === 1 ? await probe(paths[0]) : await probe(file)
    if (
      Number(check.video?.nb_frames) !== frames ||
      Math.abs(check.duration - duration_sec) > 0.01 ||
      (score && (!check.audio || Math.abs(Number(check.audio.duration) - duration_sec) > 0.01))
    ) {
      fail(`muxed duration differs from ${frames} frames at ${film.fps} fps`)
    }
  })
  return { output: target, frames, duration_sec, audio: !!score }
}

// Analyze the encoded mix. Silence and filtered RMS are independent of LUFS gating.
export async function soundReport(file) {
  const path = source(file, '.')
  const { audio, duration } = await probe(path)
  if (!audio) return { has_audio: false, duration_sec: duration }
  const rms = (name, filter) =>
    `[${name}]${filter}=f=90,astats@${name}=reset=0:measure_perchannel=none:measure_overall=RMS_level,anullsink`
  const graph = [
    '[0:a:0]asplit=3[probe][sub90][above90]',
    '[probe]silencedetect=n=-50dB:d=0.15,ebur128=peak=true:framelog=verbose[out]',
    rms('sub90', 'lowpass'),
    rms('above90', 'highpass'),
  ]
  const { stderr } = await ffmpeg(
    [
      '-loglevel',
      'info',
      ...localInput(path),
      '-filter_complex',
      graph.join(';'),
      '-map',
      '[out]',
      '-f',
      'null',
      '-',
    ],
    { maxBuffer: 32 * 1024 * 1024 },
  )
  const measurement = (pattern) => {
    const token = pattern.exec(stderr)?.[1]
    if (!token) fail(`missing FFmpeg audio measurement for ${file}`)
    return Number.isFinite(Number(token)) ? Number(token) : null
  }
  const silence = []
  let start
  for (const [, event, value] of stderr.matchAll(/silence_(start|end):\s+([\d.e+-]+)/g)) {
    if (event === 'start') start = Number(value)
    else if (start !== undefined) {
      silence.push({ start_sec: start, end_sec: Number(value) })
      start = undefined
    }
  }
  return {
    duration_sec: Number(audio.duration) || duration,
    has_audio: true,
    sample_rate: Number(audio.sample_rate),
    channels: audio.channels,
    codec: audio.codec_name,
    integrated_lufs: measurement(/\sI:\s+(\S+) LUFS/),
    true_peak_dbfs: measurement(/\sPeak:\s+(\S+) dBFS/),
    loudness_range_lu: measurement(/\sLRA:\s+(\S+) LU/),
    sub90_db: measurement(/astats@sub90[^\n]*RMS level dB:\s+(\S+)/),
    above90_db: measurement(/astats@above90[^\n]*RMS level dB:\s+(\S+)/),
    silence,
  }
}

// Read 10 ms windows instead of retaining the soundtrack. Two energy bands separate
// the attack of a high transient from a sustained bass note (and vice versa).
async function attacks(path) {
  const child = spawn(
    'ffmpeg',
    [
      '-hide_banner',
      '-v',
      'error',
      '-nostdin',
      ...localInput(path),
      '-map',
      '0:a:0',
      '-ac',
      '1',
      '-ar',
      '8000',
      '-f',
      's16le',
      '-',
    ],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  )
  let error = ''
  const ended = new Promise((resolve) => {
    child.once('error', (e) => resolve(e.message))
    child.once('close', (code) => resolve(code === 0 ? null : error || 'audio decode failed'))
  })
  child.stderr.on('data', (data) => {
    if (error.length < 5000) error += data.toString()
  })
  const changes = []
  let tail = Buffer.alloc(0)
  let current = 0,
    low = 0,
    high = 0,
    filtered = 0,
    previousLow = 0,
    previousHigh = 0
  try {
    for await (const data of child.stdout) {
      const samples = tail.length ? Buffer.concat([tail, data]) : data
      tail = samples.subarray(samples.length - (samples.length % 2))
      for (let i = 0; i + 1 < samples.length; i += 2) {
        const x = samples.readInt16LE(i) / 32768
        filtered += 0.17 * (x - filtered)
        low += filtered ** 2
        high += (x - filtered) ** 2
        if (++current !== 80) continue
        const rise = (energy, prior) => {
          if (energy < 0.00002 || energy < prior * 1.65) return 0
          return Math.sqrt(energy) - Math.sqrt(prior)
        }
        changes.push(rise(low, previousLow) + rise(high, previousHigh))
        previousLow = 0.5 * previousLow + 0.5 * low
        previousHigh = 0.5 * previousHigh + 0.5 * high
        low = high = current = 0
        if (changes.length > 360_000) fail('beat analysis is limited to one hour')
      }
    }
  } catch (error) {
    child.kill()
    throw error
  }
  const problem = await ended
  if (problem) fail(problem.trim())
  return changes
}

// Return actual onsets. Never synthesize a metronome over gaps or claim a tempo without repetition.
export async function beats(file) {
  const changes = await attacks(source(file, '.'))
  const floor = changes.reduce((peak, n) => Math.max(peak, n), 0) * 0.05
  const peaks = []
  for (const [index, n] of changes.entries()) {
    if (n <= floor) continue
    const neighbours = changes.slice(Math.max(0, index - 23), index + 24)
    const threshold = (neighbours.reduce((acc, v) => acc + v, 0) * 2.1) / neighbours.length
    if (n < threshold) continue
    const last = peaks.at(-1)
    if (last !== undefined && index - last < 12) {
      if (n > changes[last]) peaks[peaks.length - 1] = index
    } else peaks.push(index)
  }
  const intervals = peaks.slice(1).map((peak, i) => peak - peaks[i])
  let best = 0,
    bpm = null
  if (intervals.length >= 2) {
    for (let period = 24; period <= 120; period++) {
      const count = intervals.filter((d) => Math.abs(d - period) <= 2).length
      if (count <= best || count < 2 || count < intervals.length * 0.5) continue
      best = count
      const sum = intervals.reduce((sum, d) => sum + (Math.abs(d - period) <= 2 ? d : 0), 0)
      bpm = Math.round((6000 * count) / sum)
    }
  }
  return { beats: peaks.map((i) => i / 100), bpm }
}
