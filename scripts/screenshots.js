#!/usr/bin/env bun
// Drive claudeman in a real terminal over the made-up home directory, and take
// the README's pictures.
//
//   bun scripts/screenshots.js           write docs/
//   bun scripts/screenshots.js --check   only check that each screen comes up
//
// Needs tmux, and for the pictures Chrome (or $CHROME), libwebp and optipng.
// The terminal is a private tmux server with a clean environment, so nothing of
// yours is on screen. $CLAUDEMAN_BIN names a binary to use; otherwise the
// release build is made.

import { $ } from 'bun'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join, resolve } from 'node:path'
import { FEATURED, SEARCHED, makeDemoHome } from './demo-home.js'

const COLUMNS = 120
const ROWS = 34
// A cell of the terminal in the pictures, in pixels, and the margin round it.
const W = 9
const H = 19
const PAD = 14
const size = { width: COLUMNS * W + PAD * 2, height: ROWS * H + PAD * 2 }
const check = process.argv.includes('--check')
const root = resolve(import.meta.dir, '..')
const docs = join(root, 'docs')

let binary = process.env.CLAUDEMAN_BIN
if (!binary) {
  await $`cargo build --release --locked`.cwd(root)
  binary = join(root, 'target/release/claudeman')
}

const work = mkdtempSync(join(tmpdir(), 'claudeman-shots-'))
const home = join(work, 'home')
// Stand-ins for two sessions of claude that are running.
const running = [Bun.spawn(['sleep', '600']), Bun.spawn(['sleep', '600'])]
const { claude, featured } = makeDemoHome(home, running.map((p) => p.pid))

// A tmux server of its own, so no configuration or session of yours is touched.
const socket = `claudeman-shots-${process.pid}`
const tmux = (...args) => $`tmux -L ${socket} -f /dev/null ${args}`.text()
const environment = [`HOME=${home}`, `PATH=${process.env.PATH}`, 'TERM=xterm-256color', 'COLORTERM=truecolor', 'LANG=en_US.UTF-8', `TZ=${process.env.TZ ?? Intl.DateTimeFormat().resolvedOptions().timeZone}`, `CLAUDEMAN_HOME=${join(work, 'claudeman')}`]

const screen = async () => (await tmux('capture-pane', '-t', 'shots', '-p')).trimEnd()
const coloured = async () => await tmux('capture-pane', '-t', 'shots', '-p', '-e', '-N')

async function until(text) {
  for (let tries = 0; tries < 200; tries++) {
    const now = await screen()
    if (now.includes(text) && !now.includes('⟳ reading')) return
    await Bun.sleep(50)
  }
  throw new Error(`never showed “${text}”:\n${await screen()}`)
}

/** Press keys one at a time; `{text}` is typed as it is. */
async function press(...keys) {
  for (const key of keys) {
    if (typeof key === 'string') await tmux('send-keys', '-t', 'shots', key)
    else await tmux('send-keys', '-t', 'shots', '-l', key.text)
    await Bun.sleep(60)
  }
  await Bun.sleep(250)
}

const frames = []
async function shot(name, expected, seconds) {
  await until(expected)
  await Bun.sleep(300)
  frames.push({ name, seconds, ansi: await coloured() })
  console.log(`✓ ${name}`)
}

try {
  await tmux('new-session', '-d', '-s', 'shots', '-x', String(COLUMNS), '-y', String(ROWS), ['env', '-i', ...environment, binary, '--dir', claude].map((a) => `'${a.replaceAll("'", "'\\''")}'`).join(' '))
  await tmux('set-option', '-t', 'shots', 'status', 'off')
  await tmux('resize-window', '-t', 'shots', '-x', String(COLUMNS), '-y', String(ROWS))

  await until('projects · 11')
  // The newest project comes first, and the tour opens its newest session.
  await shot('projects', 'tern/quotes', 3)
  await press('Enter')
  await shot('sessions', FEATURED, 2.5)
  await press('Enter')
  await shot('session', 'you', 3)
  await press('J', 'J', 'J', 'J', 'J', 'J')
  await shot('diff', 'get_or_try_init', 4)
  await press('J', 'J', 'J', 'J', 'J')
  await shot('result', 'other carriers', 3.5)
  await press('q')
  await press('S', { text: SEARCHED }, 'Enter')
  await shot('search', 'matches', 3.5)
  await press('Escape', '4')
  await shot('config', 'configuration', 2.5)
  await press('3')
  await shot('memory', 'memory & instructions', 2.5)
  await press('9', 'l', 'j')
  await shot('cleanup', 'over 90 days old', 3.5)
  await press('7')
  await shot('stats', 'activity', 4)
  await press('t')
  await shot('themes', 'Cyberpunk', 1.5)
  await press('j', 'j', 'j', 'j', 'j', 'j', 'j', 'j', 'Enter')
  await shot('another theme', 'activity', 3)

  if (!check) await picture()
} finally {
  // tmux leaves its socket's file behind.
  const socketFile = await tmux('display-message', '-p', '#{socket_path}').catch(() => '')
  await tmux('kill-server').catch(() => {})
  if (socketFile.trim()) rmSync(socketFile.trim(), { force: true })
  running.forEach((p) => p.kill())
  rmSync(work, { recursive: true, force: true })
}

// ---------------------------------------------------------------------------
// Drawing what the terminal holds
// ---------------------------------------------------------------------------

/** The rows of a capture as cells of { char, fg, bg, bold, italic, underline }. */
function cells(ansi) {
  let style = {}
  return ansi.split('\n').slice(0, ROWS).map((line) => {
    const row = []
    for (const [, codes, text] of line.matchAll(/\x1b\[([0-9;]*)m|([^\x1b]+)/g)) {
      if (codes !== undefined) {
        const n = codes.split(';').map(Number)
        for (let i = 0; i < n.length; i++) {
          if (n[i] === 0) style = {}
          else if (n[i] === 1) style = { ...style, bold: true }
          else if (n[i] === 3) style = { ...style, italic: true }
          else if (n[i] === 4) style = { ...style, underline: true }
          else if (n[i] === 22) style = { ...style, bold: false }
          else if (n[i] === 23) style = { ...style, italic: false }
          else if (n[i] === 24) style = { ...style, underline: false }
          else if (n[i] === 39) style = { ...style, fg: undefined }
          else if (n[i] === 49) style = { ...style, bg: undefined }
          else if ((n[i] === 38 || n[i] === 48) && n[i + 1] === 2) {
            style = { ...style, [n[i] === 38 ? 'fg' : 'bg']: `rgb(${n[i + 2]},${n[i + 3]},${n[i + 4]})` }
            i += 4
          }
        }
        continue
      }
      for (const { segment } of new Intl.Segmenter().segment(text)) {
        row.push({ char: segment, ...style })
        if (Bun.stringWidth(segment) === 2) row.push({ char: '', ...style })
      }
    }
    return row
  })
}

/** Lines and blocks are drawn as shapes, so that they join whatever the font. */
function shape(char, x, y, colour) {
  const [cx, cy, r] = [x + W / 2, y + H / 2, 5]
  const stroke = (d, width = 1) => `<path d="${d}" stroke="${colour}" stroke-width="${width}" fill="none"/>`
  const fill = (left, top, width, height) => `<rect x="${left}" y="${top}" width="${width}" height="${height}" fill="${colour}"/>`
  const lines = {
    '─': `M${x} ${cy}h${W}`,
    '│': `M${cx} ${y}v${H}`,
    '╭': `M${x + W} ${cy}H${cx + r}Q${cx} ${cy} ${cx} ${cy + r}V${y + H}`,
    '╮': `M${x} ${cy}H${cx - r}Q${cx} ${cy} ${cx} ${cy + r}V${y + H}`,
    '╰': `M${x + W} ${cy}H${cx + r}Q${cx} ${cy} ${cx} ${cy - r}V${y}`,
    '╯': `M${x} ${cy}H${cx - r}Q${cx} ${cy} ${cx} ${cy - r}V${y}`,
    '├': `M${cx} ${y}v${H}M${cx} ${cy}H${x + W}`,
    '┤': `M${cx} ${y}v${H}M${cx} ${cy}H${x}`,
    '┬': `M${x} ${cy}h${W}M${cx} ${cy}V${y + H}`,
    '┴': `M${x} ${cy}h${W}M${cx} ${cy}V${y}`,
    '┼': `M${x} ${cy}h${W}M${cx} ${y}v${H}`,
  }
  if (lines[char]) return stroke(lines[char])
  if (char === '┃') return stroke(`M${cx} ${y}v${H}`, 3)
  if (char === '■') return fill(x + 0.5, cy - 4, 8, 8)
  const eighth = '▏▎▍▌▋▊▉█'.indexOf(char)
  if (eighth >= 0) return fill(x, y, (W * (eighth + 1)) / 8, H)
  const level = '▁▂▃▄▅▆▇'.indexOf(char)
  if (level >= 0) return fill(x, y + H - (H * (level + 1)) / 8, W, (H * (level + 1)) / 8)
  return null
}

function xml(text) {
  return text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`)
}

function svg(ansi) {
  const rows = cells(ansi)
  // The margin takes the screen's own colour, which is behind the frame of the
  // first pane, just under the header.
  const screen = rows[1]?.[0]?.bg ?? '#1f1f1e'
  const backgrounds = []
  const glyphs = []
  rows.forEach((row, r) => {
    const y = PAD + r * H
    for (let c = 0; c < row.length; ) {
      let end = c + 1
      while (end < row.length && row[end].bg === row[c].bg) end++
      if (row[c].bg && row[c].bg !== screen) backgrounds.push(`<rect x="${PAD + c * W}" y="${y}" width="${(end - c) * W}" height="${H}" fill="${row[c].bg}"/>`)
      c = end
    }
    row.forEach((cell, c) => {
      const x = PAD + c * W
      const colour = cell.fg ?? '#ddd'
      if (cell.char === ' ' || cell.char === '') return
      const drawn = shape(cell.char, x, y, colour)
      if (drawn) return glyphs.push(drawn)
      const wide = Bun.stringWidth(cell.char) === 2 ? 2 : 1
      const styles = [cell.bold && 'font-weight="bold"', cell.italic && 'font-style="italic"', cell.underline && 'text-decoration="underline"'].filter(Boolean).join(' ')
      glyphs.push(`<text x="${x + (wide * W) / 2}" y="${y + 14}" fill="${colour}" ${styles}>${xml(cell.char)}</text>`)
    })
  })
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size.width}" height="${size.height}" font-family="Menlo, 'DejaVu Sans Mono', Consolas, monospace" font-size="14.6" text-anchor="middle">
<rect width="100%" height="100%" rx="10" fill="${screen}"/>${backgrounds.join('')}${glyphs.join('')}</svg>`
}

function chrome() {
  const found = [
    process.env.CHROME,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Google Chrome Beta.app/Contents/MacOS/Google Chrome Beta',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
    Bun.which('google-chrome'),
    Bun.which('chromium'),
    Bun.which('chromium-browser'),
  ].find((path) => path && existsSync(path))
  if (!found) throw new Error('no Chrome found: set $CHROME')
  return found
}

/** A picture of `page`, `width` by `height` CSS pixels, at `scale`. */
async function render(page, png, { width, height }, scale) {
  // Headless Chrome's viewport is shorter than its window, and what it puts in
  // the strip below is not to be relied on: ask for more and cut it off.
  const tall = join(work, `${basename(png)}.tall.png`)
  const cut = join(work, `${basename(png)}.webp`)
  const flags = ['--headless=new', '--disable-gpu', '--hide-scrollbars', '--default-background-color=00000000', `--force-device-scale-factor=${scale}`, `--window-size=${width},${height + 200}`, `--user-data-dir=${join(work, 'chrome')}`, `--screenshot=${tall}`, `file://${page}`]
  await $`${chrome()} ${flags}`.quiet()
  await $`cwebp -quiet -lossless -crop 0 0 ${width * scale} ${height * scale} ${tall} -o ${cut}`
  await $`dwebp -quiet ${cut} -o ${png}`
}

async function picture() {
  mkdirSync(docs, { recursive: true })
  const animation = ['-loop', '0', '-min_size']
  for (const [i, frame] of frames.entries()) {
    const page = join(work, `${i}.svg`)
    const png = join(work, `${i}.png`)
    writeFileSync(page, svg(frame.ansi))
    await render(page, png, size, 1.5)
    animation.push('-d', String(frame.seconds * 1000), '-lossless', '-q', '100', '-m', '6', png)
    if (frame.name === 'diff') await Bun.write(join(docs, 'session.png'), Bun.file(png))
  }
  // Lossless, so that text stays sharp; only what changes is stored again.
  await $`img2webp ${animation} -o ${join(docs, 'tour.webp')}`.quiet()

  const page = join(work, 'export.html')
  await $`${binary} --dir ${claude} export ${featured} -o ${page}`.env({ ...process.env, HOME: home, CLAUDEMAN_HOME: join(work, 'claudeman') }).quiet()
  await render(page, join(docs, 'export.png'), { width: 1080, height: 760 }, 1.5)
  await $`optipng -quiet -o7 -strip all ${join(docs, 'session.png')} ${join(docs, 'export.png')}`
  for (const name of ['tour.webp', 'session.png', 'export.png']) {
    console.log(`docs/${name}  ${Math.round(Bun.file(join(docs, name)).size / 1024)} KB`)
  }
}
