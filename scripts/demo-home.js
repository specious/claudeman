// A made-up home directory with a Claude Code history in it, for screenshots and
// for trying claudeman without pointing it at anyone's real sessions. What is in
// it is in demo-content.js; the session the screenshots open is written here.
//
//   bun scripts/demo-home.js <directory> [pids of sessions to show as running]

import { mkdirSync, utimesSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { CLAUDE_FILES, FOLLOWUPS, PROJECTS, QUICK, REPLIES, SAID } from './demo-content.js'

const HOUR = 3600e3
const DAY = 24 * HOUR
/** How many days back the history goes. */
const SPAN = 165
const OPUS = 'claude-opus-5-5'
const SONNET = 'claude-sonnet-5-5'
const HAIKU = 'claude-haiku-5-5'
/** Dollars a million tokens: input, output, cache read, cache write. */
const PRICES = { [OPUS]: [5, 25, 0.5, 6.25], [SONNET]: [3, 15, 0.3, 3.75], [HAIKU]: [1, 5, 0.1, 1.25] }
/** The hours a day's work starts in, the busier ones more than once. */
const HOURS = [8, 9, 9, 10, 10, 10, 11, 11, 11, 12, 13, 14, 14, 14, 15, 15, 15, 16, 16, 16, 17, 17, 18, 21, 22, 22, 23]
/** Sessions that left far more behind than most, in bytes. */
const HEAVY = {
  'Replay a day of telemetry to reproduce the leak': 21e6,
  'Open a 40 MB export without freezing the tab': 14e6,
  'Keep the map smooth with 4,000 vehicles': 11e6,
  'Make Stripe webhooks idempotent': 7e6,
}

/** Sessions that ran in a git worktree of their repository, by its name. */
const WORKTREES = {
  'Stream CSV rate imports into Postgres with COPY': 'csv-copy',
  'Rate limit per API key with a token bucket': 'limits',
  'Partition the quotes table by month': 'by-month',
}
/** Of those, the ones not yet removed. */
const STANDING = ['csv-copy']

/** The session the screenshots open, and the word they search for. */
export const FEATURED = 'Stop one slow carrier stalling every quote'
export const SEARCHED = 'backpressure'

// The same numbers on every run.
let seed = 7
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647
const between = (low, high) => Math.floor(low + random() * (high - low))
const chance = (share) => random() < share
const pick = (list) => list[between(0, list.length)]
const uuid = () => 'xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx'.replace(/x/g, () => between(0, 16).toString(16))

/** Write a file, dated `when` if given. Anything not text is written as JSON. */
function write(path, content, when) {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, typeof content === 'string' ? content : JSON.stringify(content, null, 2) + '\n')
  if (when) utimesSync(path, new Date(when), new Date(when))
}

const lines = (records) => records.map((r) => JSON.stringify({ ...r, timestamp: new Date(r.timestamp).toISOString() })).join('\n') + '\n'

/** One session file being written, a record at a time. */
class Session {
  constructor(cwd, { model = OPUS, branch = 'main' } = {}) {
    Object.assign(this, { cwd, model, branch, at: 0, id: uuid(), last: null, records: [], prompts: [], subagents: [] })
    Object.assign(this, { cost: 0, added: 0, removed: 0 })
  }

  push(record, seconds = 4) {
    this.at += seconds * 1000
    const id = uuid()
    this.records.push({ ...record, uuid: id, parentUuid: this.last, timestamp: this.at, cwd: this.cwd, gitBranch: this.branch, version: '2.1.140', sessionId: this.id })
    this.last = id
  }

  user(text, seconds = 40) {
    this.push({ type: 'user', message: { role: 'user', content: text } }, seconds)
    this.prompts.push({ display: text, project: this.cwd, sessionId: this.id, timestamp: this.at })
  }

  reply(block, output = between(80, 1100)) {
    const usage = { input_tokens: between(3, 60), output_tokens: output, cache_read_input_tokens: between(18_000, 150_000), cache_creation_input_tokens: between(300, 5000) }
    const spent = [usage.input_tokens, usage.output_tokens, usage.cache_read_input_tokens, usage.cache_creation_input_tokens]
    this.cost += spent.reduce((sum, n, i) => sum + (n * PRICES[this.model][i]) / 1e6, 0)
    const id = uuid()
    this.push({ type: 'assistant', requestId: id, effort: 'high', message: { id, role: 'assistant', model: this.model, content: [block], usage } })
  }

  say(text, output) {
    this.reply({ type: 'text', text }, output)
  }

  think(thinking) {
    this.reply({ type: 'thinking', thinking })
    this.records.at(-1).thinkingDurationMs = between(2000, 9000)
  }

  tool(name, input, output, result = {}, seconds = 3) {
    const id = `toolu_${uuid().slice(0, 18)}`
    this.reply({ type: 'tool_use', id, name, input })
    // As Claude Code does, an edit's result names the file.
    const toolUseResult = result.structuredPatch || result.type === 'create' ? { filePath: input.file_path, structuredPatch: [], ...result } : result
    this.push({ type: 'user', toolUseResult, message: { role: 'user', content: [{ type: 'tool_result', tool_use_id: id, content: output }] } }, seconds)
    for (const line of result.structuredPatch?.flatMap((hunk) => hunk.lines) ?? []) {
      if (line[0] === '+') this.added++
      if (line[0] === '-') this.removed++
    }
    if (result.type === 'create') this.added += result.content.trimEnd().split('\n').length
    return id
  }

  /** Call a subagent, which gets a transcript of its own. */
  agent(description, prompt, answer, work) {
    const call = this.tool('Agent', { description, prompt }, answer, {}, between(40, 200))
    const side = new Session(this.cwd, { model: HAIKU, branch: this.branch })
    side.at = this.records.at(-2).timestamp
    work(side)
    side.say(answer)
    this.cost += side.cost
    this.subagents.push({ call, side })
  }

  worked(seconds) {
    this.push({ type: 'system', subtype: 'turn_duration', durationMs: seconds * 1000 }, 1)
  }

  /** Move the whole session in time so that it ends at `when`. */
  endAt(when) {
    const by = when - this.at
    const all = [...this.records, ...this.subagents.flatMap((a) => a.side.records)]
    for (const record of [...all, ...this.prompts]) record.timestamp += by
    this.at = when
  }

  /** Write the files. `bytes` pads the transcript as Claude Code's own bookkeeping would. */
  save(projectDir, title, bytes = 0) {
    const meta = [
      { type: 'ai-title', aiTitle: title, sessionId: this.id },
      { type: 'cost-state', totalCostUSD: Math.round(this.cost * 100) / 100, totalLinesAdded: this.added, totalLinesRemoved: this.removed, sessionId: this.id },
    ]
    const bulk = bytes ? JSON.stringify({ type: 'api-request-blob', data: 'x'.repeat(bytes) }) + '\n' : ''
    write(join(projectDir, `${this.id}.jsonl`), bulk + lines(this.records) + meta.map((r) => JSON.stringify(r)).join('\n') + '\n', this.at)
    for (const [n, { call, side }] of this.subagents.entries()) {
      const agent = join(projectDir, this.id, 'subagents', `agent-a${n + 1}`)
      write(`${agent}.jsonl`, lines(side.records.map((r) => ({ ...r, isSidechain: true, sessionId: this.id }))), this.at)
      write(`${agent}.meta.json`, { toolUseId: call })
    }
  }
}

const patch = (start, changed) => ({ structuredPatch: [{ oldStart: start, newStart: start, lines: changed }] })

/** The session the screenshots open: a lock held across an await. */
function featured(cwd) {
  const file = (name) => join(cwd, name)
  const s = new Session(cwd, { branch: 'fix/tariff-lock' })

  s.user('p99 on /quote goes past 2 s whenever one carrier’s tariff API is slow, even for quotes that never touch that carrier. Why?')
  s.think('Requests that share no data slow down together, so they share something else: a lock or a bounded pool. Look for a guard that lives across an await.')
  s.say('Quotes with nothing in common shouldn’t slow down together, so I’ll look for a lock held across an `.await`.')
  s.tool('Grep', { pattern: '\\.lock\\(\\)\\.await', path: file('src') }, 'src/tariff/cache.rs:37:        let mut cache = self.cache.lock().await;')
  s.tool('Read', { file_path: file('src/tariff/cache.rs') }, Array.from({ length: 72 }, (_, i) => `${i + 1}\t// …`).join('\n'))
  s.say('There it is. The guard from line 37 lives to the end of `get`, so every quote waits while any one carrier answers.')
  s.tool('Edit', { file_path: file('src/tariff/cache.rs') }, 'The file has been updated.', patch(21, [
    ' pub struct TariffCache {',
    '-    cache: tokio::sync::Mutex<HashMap<Key, Tariff>>,',
    '+    // A cell for each tariff. A published one never changes.',
    '+    cells: parking_lot::Mutex<HashMap<Key, Arc<OnceCell<Tariff>>>>,',
    '     carriers: Carriers,',
    ' }',
  ]))
  s.tool('Edit', { file_path: file('src/tariff/cache.rs') }, 'The file has been updated.', patch(36, [
    '     pub async fn get(&self, key: Key) -> Result<Tariff, FetchError> {',
    '-        let mut cache = self.cache.lock().await;',
    '-        if let Some(tariff) = cache.get(&key) {',
    '-            return Ok(tariff.clone());',
    '-        }',
    '-        let tariff = self.carriers.fetch(&key).await?;',
    '-        cache.insert(key, tariff.clone());',
    '-        Ok(tariff)',
    '+        // Locked only to find the cell, never while a carrier answers.',
    '+        let cell = self.cells.lock().entry(key.clone()).or_default().clone();',
    '+        // One fetch a tariff however many ask, and no one else waits.',
    '+        cell.get_or_try_init(|| self.carriers.fetch(&key)).await.cloned()',
  ]))
  s.tool('Write', { file_path: file('tests/stall.rs') }, 'File created successfully', {
    type: 'create',
    content: `#[tokio::test(start_paused = true)]
async fn a_slow_carrier_stalls_only_its_own_quotes() {
    let cache = Arc::new(TariffCache::new(Carriers::slow("north", Duration::from_secs(2))));
    let slow = tokio::spawn({
        let cache = cache.clone();
        async move { cache.get(Key::new("north", 7)).await }
    });
    yield_now().await;

    let other = timeout(Duration::from_millis(1), cache.get(Key::new("south", 3))).await;
    assert!(other.is_ok(), "waited for another carrier");
    slow.await.unwrap().unwrap();
}
`,
  })
  s.tool('Bash', { command: 'cargo nextest run -p quotes tariff', description: 'Run the tariff tests' }, '    Finished `test` profile [unoptimized + debuginfo] target(s) in 4.02s\n    Starting 6 tests across 2 binaries\n        PASS [   0.006s] quotes::stall a_slow_carrier_stalls_only_its_own_quotes\n        PASS [   0.004s] quotes tariff::cache::tests::fetches_once\n     Summary [   0.019s] 6 tests run: 6 passed, 0 skipped', {}, 9)
  s.tool('Bash', { command: 'scripts/load.sh --slow north=2s', description: 'Load /quote with one carrier slowed' }, 'quotes for other carriers   p50  3ms   p99   11ms\nquotes for north            p50  4ms   p99 2020ms\n0 errors in 48,112 requests', {}, 40)
  s.say(`Every quote was waiting on one lock, held while a carrier answered. The lock now only finds a cell, and each tariff is fetched once however many ask for it.

| p99 with one carrier at 2 s | before | after |
|---|---|---|
| quotes for other carriers | 2.31 s | **11 ms** |
| quotes for the slow one | 4.20 s | 2.02 s |

The test runs on tokio’s paused clock, so it fails on the old code without sleeping.`, 720)
  s.worked(161)

  s.user('Nice. Is anything else holding a guard across an await?', 25)
  s.say('I’ll have a subagent go through the whole workspace.')
  s.agent(
    'Audit guards held across .await',
    'Find every mutex or RwLock guard alive across an await in this workspace.',
    'Two. session.rs holds a tokio guard while writing to Redis: worth fixing. metrics.rs holds one over a send that cannot block: harmless.',
    (side) => {
      side.tool('Grep', { pattern: 'lock\\(\\)|read\\(\\)|write\\(\\)', path: file('src') }, 'src/session.rs:52\nsrc/metrics.rs:19')
      side.tool('Read', { file_path: file('src/session.rs') }, 'ok')
    },
  )
  s.tool('Edit', { file_path: file('src/session.rs') }, 'The file has been updated.', patch(52, [
    '-    let mut sessions = self.sessions.lock().await;',
    '-    let session = sessions.entry(id).or_insert_with(Session::new);',
    '+    let session = self.sessions.lock().await.entry(id).or_insert_with(Session::new).clone();',
    '     self.redis.set(id, &session).await?;',
  ]))
  s.say('One more that mattered, in `session.rs`, now fixed. Clippy’s `await_holding_lock` would not have caught either: it doesn’t look at tokio’s guards.')
  s.worked(88)
  return s
}

/** A tool call of the kind most of a session is made of. */
function work(s, project) {
  const { lang, files } = project
  const file_path = join(s.cwd, pick(files))
  const roll = between(0, 100)
  if (roll < 32) return s.tool('Read', { file_path }, 'ok')
  if (roll < 58) return s.tool('Bash', { command: pick(REPLIES[lang].commands) }, 'ok', {}, between(3, 60))
  if (roll < 80) return s.tool('Edit', { file_path }, 'The file has been updated.', patch(between(3, 90), [' context', '-old', '+new', ...Array(between(0, 6)).fill('+more')]))
  if (roll < 92) return s.tool('Grep', { pattern: 'TODO|FIXME', path: s.cwd }, 'ok')
  if (roll < 95) return s.tool('Write', { file_path }, 'File created successfully', { type: 'create', content: 'line\n'.repeat(between(8, 90)) })
  if (roll < 98) return s.tool('Glob', { pattern: '**/*.toml' }, 'ok')
  if (project.config['.mcp.json']) return s.tool('mcp__postgres__query', { sql: 'explain select 1' }, 'ok')
  return s.tool('WebSearch', { query: 'release notes' }, 'ok')
}

/** A session nobody will open: a few turns of the usual. */
function ordinary(project, cwd, title, quick) {
  const branch = !quick && chance(0.3) ? title.toLowerCase().split(' ').slice(0, 3).join('-').replace(/[^a-z0-9-]/g, '') : 'main'
  const s = new Session(cwd, { model: chance(0.68) ? OPUS : SONNET, branch })
  const replies = REPLIES[project.lang]
  const [role, text] = SAID[title] ?? []
  s.user(role === 'you' ? text : quick ? `${title}${/^(Why|Is) /.test(title) ? '?' : '.'}` : `${title}.`)
  const turns = quick ? between(1, 3) : between(2, 8)
  for (let turn = 1; turn <= turns; turn++) {
    if (turn === 1 && role === 'thinking') s.think(text)
    s.say(pick(replies.open))
    if (turn === 1 && role === 'grep') s.tool('Grep', { pattern: 'channel', path: join(cwd, 'src') }, text)
    for (let n = quick ? between(1, 4) : between(2, 11); n > 0; n--) work(s, project)
    if (!quick && chance(0.05)) s.agent('Check the callers', 'Find every caller and say which would break.', 'None of the callers would break.', (side) => work(side, project))
    s.say(turn === turns && role === 'claude' ? text : pick(replies.done))
    s.worked(between(30, quick ? 120 : 600))
    if (turn < turns) {
      // Some are picked up again another day.
      if (chance(0.12)) s.at += DAY
      s.user(pick(FOLLOWUPS), between(30, 300))
    }
  }
  return s
}

/** When a session `age` days old ended: in working hours, mostly on a weekday. */
function dated(age, now) {
  if (age < 1) return now - age * DAY
  const date = new Date(now - Math.floor(age) * DAY)
  if (date.getDay() === 6 && !chance(0.12)) date.setDate(date.getDate() - 1)
  if (date.getDay() === 0 && !chance(0.12)) date.setDate(date.getDate() + 1)
  date.setHours(pick(HOURS), between(0, 60), between(0, 60), 0)
  return Math.min(date.getTime(), now - 6 * HOUR)
}

export function makeDemoHome(home, livePids = []) {
  seed = 7
  const claude = join(home, '.claude')
  const now = Date.now()
  const history = []
  // Named as Claude Code would name them for a tidier home than this one.
  const folder = (project) => join(claude, 'projects', `-Users-sam-${project.dir.replaceAll('/', '-')}`)
  const cwdOf = (project) => join(home, project.dir)

  function keep(s, project, title, bytes) {
    // Claude Code files a worktree's sessions apart, under where it made it.
    const tree = WORKTREES[title]
    s.save(folder(project) + (tree ? `--claude-worktrees-${tree}` : ''), title, bytes)
    history.push(...s.prompts.map((p) => ({ ...p })))
  }

  const main = featured(cwdOf(PROJECTS[0]))
  main.endAt(now - 40e3)
  keep(main, PROJECTS[0], FEATURED, 3_800_000)

  const titled = PROJECTS.flatMap((project) =>
    project.titles.map((title, i) => ({ project, title, age: project.offset + SPAN * ((i + random() * 0.8) / project.titles.length) ** 1.25 })),
  )
  for (const [lang, titles] of Object.entries(QUICK)) {
    for (const title of titles) {
      const project = pick(PROJECTS.filter((p) => (lang === 'any' ? p.lang !== 'shell' : p.lang === lang)))
      titled.push({ project, title, quick: true, age: 0.6 + SPAN * random() ** 1.2 })
    }
  }

  let running
  for (const { project, title, quick, age } of titled) {
    const tree = WORKTREES[title]
    const cwd = tree ? join(cwdOf(project), '.claude/worktrees', tree) : cwdOf(project)
    if (STANDING.includes(tree)) mkdirSync(cwd, { recursive: true })
    const s = ordinary(project, cwd, title, quick)
    // The newest of the second project is still at work.
    const busy = !running && project === PROJECTS[1]
    s.endAt(busy ? now - 3 * 60e3 : dated(age, now))
    if (busy) running = s
    const bytes = HEAVY[title] ?? Math.round((quick ? 12_000 : 90_000) * Math.exp(random() * 3.4))
    keep(s, project, title, bytes)
    // Claude Code keeps a copy of each file it edits, for rewinding.
    if (!quick && age < 40) for (let n = between(2, 12); n > 0; n--) write(join(claude, 'file-history', s.id, `${uuid().slice(0, 16)}@v1`), 'x'.repeat(between(2_000, 40_000)), s.at)
  }

  history.sort((a, b) => a.timestamp - b.timestamp)
  write(join(claude, 'history.jsonl'), history.map((h) => JSON.stringify(h)).join('\n') + '\n')

  for (const [path, content] of Object.entries(CLAUDE_FILES)) write(join(claude, path), content, now - between(3, 90) * DAY)
  for (const project of PROJECTS) {
    const cwd = cwdOf(project)
    mkdirSync(cwd, { recursive: true })
    write(join(cwd, 'CLAUDE.md'), project.claudeMd, now - between(5, 80) * DAY)
    for (const [path, content] of Object.entries(project.config)) write(join(cwd, path), content, now - between(5, 80) * DAY)
    if (!project.memories.length) continue
    const memory = join(folder(project), 'memory')
    let written = now - project.offset * DAY - 2 * HOUR
    write(join(memory, 'MEMORY.md'), project.memories.map(([slug, , about]) => `- [${slug}](${slug}.md): ${about}`).join('\n') + '\n', written)
    for (const [slug, type, about, body] of project.memories) {
      write(join(memory, `${slug}.md`), `---\nname: ${slug}\ndescription: ${about}\nmetadata:\n  type: ${type}\n---\n\n${about}.\n\n${body}\n`, written)
      written -= between(2, 20) * DAY
    }
  }

  for (const [dir, files, size] of [['shell-snapshots', 14, 90_000], ['debug', 30, 320_000], ['paste-cache', 60, 9_000], ['plugins/cache/official', 180, 24_000]]) {
    for (let n = 0; n < files; n++) write(join(claude, dir, `${uuid()}.txt`), 'x'.repeat(between(size / 4, size)), now - between(1, 90) * DAY)
  }
  // Rewind copies of a few sessions that are no longer there.
  for (let n = 0; n < 9; n++) {
    const dir = join(claude, 'file-history', uuid())
    const when = now - between(40, 150) * DAY
    for (let copy = between(2, 9); copy > 0; copy--) write(join(dir, `${uuid().slice(0, 16)}@v1`), 'x'.repeat(between(4_000, 60_000)), when)
    utimesSync(dir, new Date(when), new Date(when))
  }
  // The featured one has just answered; the other is working.
  for (const [i, [session, status]] of [[main, 'idle'], [running, 'busy']].entries()) {
    if (livePids[i]) write(join(claude, 'sessions', `${livePids[i]}.json`), { pid: livePids[i], sessionId: session.id, status })
  }
  return { claude, featured: main.id }
}

if (import.meta.main) {
  const [home, ...pids] = process.argv.slice(2)
  if (!home) {
    console.error('usage: bun scripts/demo-home.js <directory> [pid ...]')
    process.exit(2)
  }
  const { claude } = makeDemoHome(home, pids.map(Number))
  console.log(`claudeman --dir ${claude}`)
}
