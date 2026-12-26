#!/usr/bin/env bun
// Take obsession's themes and stylesheet, so the terminal UI and the HTML
// exports look like the viewer they are modelled on.
//
//   bun scripts/sync-obsession.js [path to obsession, default ../obsession]
//
// The results are checked in: building claudeman does not need obsession.

import { copyFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dir, '..')
const obsession = resolve(process.argv[2] ?? join(root, '..', 'obsession'))

const { THEMES } = await import(join(obsession, 'src/themes.js'))
const themes = Object.entries(THEMES).map(([key, { label, vars }]) => ({ key, label, vars }))

writeFileSync(join(root, 'assets/themes.json'), JSON.stringify(themes, null, 2) + '\n')
copyFileSync(join(obsession, 'src/style.css'), join(root, 'assets/obsession.css'))

console.log(`${themes.length} themes and style.css taken from ${obsession}`)
