#!/usr/bin/env bun
// Releases, in two steps, so that a version can be looked over before anything
// leaves this machine.
//
//   bun scripts/release.js patch|minor|major|X.Y.Z   write and commit the version
//   bun scripts/release.js publish [--yes]           tag it and push: GitHub builds it
//   bun scripts/release.js notes [X.Y.Z]             a version's notes, as released
//
// The notes of a release are its section of CHANGELOG.md, written under
// "## Unreleased" as changes are made. If nothing is there, the commit titles
// since the last release are put there to start from.

import { $ } from 'bun'
import { readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dir, '..')
const file = (name) => join(root, name)
const read = (name) => readFileSync(file(name), 'utf8')
const git = async (...args) => (await $`git ${args}`.cwd(root).text()).trim()
const fail = (message) => {
  console.error(`release: ${message}`)
  process.exit(1)
}

const current = () => read('Cargo.toml').match(/^version = "(.+)"$/m)?.[1] ?? fail('no version in Cargo.toml')

/** A section of the changelog: everything under its heading, to the next one. */
function section(name) {
  const lines = read('CHANGELOG.md').split('\n')
  const from = lines.findIndex((l) => l === `## ${name}` || l.startsWith(`## ${name} `))
  if (from < 0) return null
  const to = lines.findIndex((l, i) => i > from && l.startsWith('## '))
  return lines.slice(from + 1, to < 0 ? undefined : to).join('\n').trim()
}

function next(version, bump) {
  const parts = version.split('.').map(Number)
  const at = ['major', 'minor', 'patch'].indexOf(bump)
  if (at >= 0) return parts.map((n, i) => (i < at ? n : i === at ? n + 1 : 0)).join('.')
  if (!/^\d+\.\d+\.\d+$/.test(bump)) fail(`say patch, minor, major, a version, publish or notes; not “${bump}”`)
  if (Bun.semver.order(bump, version) <= 0) fail(`${bump} is not after ${version}`)
  return bump
}

/** Refuse unless on main with nothing uncommitted, bar the files in `but`. */
async function ready(but = []) {
  if ((await git('branch', '--show-current')) !== 'main') fail('switch to main first')
  const dirty = (await $`git status --porcelain`.cwd(root).text()).split('\n').filter((l) => l && !but.includes(l.slice(3)))
  if (dirty.length) fail(`commit or set aside these first:\n${dirty.join('\n')}`)
}

const signs = async () => (await $`git config --get user.signingkey`.cwd(root).nothrow().text()).trim() !== ''

const tagged = async (tag) => (await git('tag', '--list', tag)) !== ''

async function draftNotes(since) {
  const range = (await tagged(since)) ? [`${since}..HEAD`] : []
  const titles = await git('log', '--reverse', '--format=- %s', ...range)
  if (!titles) fail(`nothing has been committed since ${since}`)
  writeFileSync(file('CHANGELOG.md'), read('CHANGELOG.md').replace(/^## Unreleased$/m, () => `## Unreleased\n\n${titles}`))
  const editor = process.env.VISUAL || process.env.EDITOR
  if (!editor || !process.stdin.isTTY) fail('drafted the notes under “## Unreleased” in CHANGELOG.md: edit them, then run this again')
  // The variable may carry arguments, as "code --wait" does.
  const edited = Bun.spawnSync(['sh', '-c', `${editor} "$1"`, 'sh', file('CHANGELOG.md')], { stdio: ['inherit', 'inherit', 'inherit'] })
  if (!edited.success) fail('the editor did not exit cleanly')
}

async function prepare(bump) {
  await ready(['CHANGELOG.md'])
  const from = current()
  const version = next(from, bump)
  if (await tagged(`v${version}`)) fail(`v${version} is already tagged`)
  if (section('Unreleased') === null) fail('CHANGELOG.md has no “## Unreleased” heading')
  if (!section('Unreleased')) await draftNotes(`v${from}`)
  if (!section('Unreleased')) fail('there are no notes for this release')

  const touched = ['Cargo.toml', 'Cargo.lock', 'CHANGELOG.md']
  const before = touched.map(read)
  const restore = () => touched.forEach((name, i) => writeFileSync(file(name), before[i]))
  const today = new Date().toLocaleDateString('sv')
  writeFileSync(file('CHANGELOG.md'), read('CHANGELOG.md').replace(/^## Unreleased$/m, () => `## Unreleased\n\n## ${version} - ${today}`))
  writeFileSync(file('Cargo.toml'), read('Cargo.toml').replace(/^version = ".+"$/m, () => `version = "${version}"`))
  try {
    await $`cargo update --workspace --offline --quiet`.cwd(root)
    await $`cargo fmt --check`.cwd(root)
    await $`cargo clippy --all-targets --locked --quiet -- -D warnings`.cwd(root)
    await $`cargo test --locked --quiet`.cwd(root)
  } catch {
    restore()
    fail('the checks failed; nothing was changed')
  }
  const sign = (await signs()) ? ['-S'] : []
  await $`git commit ${sign} --quiet -m ${`Version ${version}`} -- ${touched}`.cwd(root)
  console.log(`\nCommitted version ${version}. Its notes:\n\n${section(version)}\n`)
  console.log('Look it over, then: bun scripts/release.js publish')
}

async function publish(yes) {
  await ready()
  const version = current()
  const tag = `v${version}`
  const notes = section(version) || fail(`CHANGELOG.md has no notes for ${version}`)
  await $`git fetch --quiet --tags origin main`.cwd(root)
  if (await tagged(tag)) fail(`${tag} is already tagged: write a new version first`)
  const behind = await $`git merge-base --is-ancestor origin/main HEAD`.cwd(root).nothrow()
  if (behind.exitCode !== 0) fail('origin/main has commits this branch lacks')

  console.log(`${tag}, from ${await git('log', '-1', '--format=%h %s')}\n\n${notes}\n`)
  if (!yes && !/^y(es)?$/i.test(prompt('Tag it, push main and the tag, and publish? [y/N]') ?? '')) fail('nothing was published')

  const sign = (await signs()) ? '-s' : '-a'
  // Whitespace only: the default would take Markdown's headings for comments.
  await $`git tag ${sign} --cleanup=whitespace -m ${`claudeman ${version}\n\n${notes}`} ${tag}`.cwd(root)
  try {
    await $`git push --atomic origin main ${tag}`.cwd(root)
  } catch {
    await $`git tag -d ${tag}`.cwd(root).quiet()
    fail('the push failed; the tag was taken back')
  }
  console.log('Pushed. The Release workflow builds and publishes it: gh run watch')
}

const [command, argument] = process.argv.slice(2)
if (command === 'notes') {
  const version = argument ?? current()
  console.log(section(version) || fail(`CHANGELOG.md has no notes for ${version}`))
} else if (command === 'publish') {
  await publish(argument === '--yes')
} else if (command) {
  await prepare(command)
} else {
  console.log(read('scripts/release.js').split('\n').slice(1, 11).join('\n').replace(/^\/\/ ?/gm, ''))
}
