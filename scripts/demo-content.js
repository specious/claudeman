// What fills the made-up home directory: the home of a freelancer, with four
// clients' code beside their own open source. The clients are invented, and so is
// every session. The open source (claudeman, obsession, bizlog, dotfiles) is the
// author's, under titles written for the demo.
//
// Titles run from newest to oldest. Each is used once.

const RUST = {
  lang: 'rust',
  files: ['src/lib.rs', 'src/main.rs', 'src/config.rs', 'src/error.rs', 'tests/api.rs', 'Cargo.toml'],
}
const WEB = {
  lang: 'js',
  files: ['src/App.tsx', 'src/lib/api.ts', 'src/components/Table.tsx', 'src/store.ts', 'package.json', 'vite.config.ts'],
}
const JS = {
  lang: 'js',
  files: ['src/App.jsx', 'src/parse.js', 'src/render.js', 'test/parse.test.js', 'package.json'],
}

/** `offset` is how many days ago the project was last worked on. */
export const PROJECTS = [
  {
    ...RUST,
    dir: 'work/tern/quotes',
    offset: 0.1,
    files: ['src/quote.rs', 'src/tariff/cache.rs', 'src/carriers.rs', 'src/api/mod.rs', 'migrations/0007_bookings.sql', 'Cargo.toml'],
    titles: [
      'Stream CSV rate imports into Postgres with COPY',
      'Rate limit per API key with a token bucket',
      'Return problem+json errors from every handler',
      'Partition the quotes table by month',
      'Trace a quote end to end with OpenTelemetry',
      'Round surcharges the way the contracts say',
      'Make booking idempotent under client retries',
      'Migrate money from f64 to rust_decimal',
      'Check SQL at compile time with sqlx prepare',
      'Drain in-flight quotes on shutdown',
      'Cut the cold start of the quote service',
      'Fuzz the postcode range parser',
      'Fix fuel surcharge dates at month boundaries',
      'Property-test zone lookup against the old service',
      'Paginate bookings by cursor instead of offset',
      'Rotate webhook signing secrets without downtime',
      'Speed up zone lookup with an interval tree',
      'Explain the slow query behind the invoice export',
      'Retry carrier calls with jittered backoff',
      'Split the crate into domain and API',
      'Document the quote API with utoipa',
      'Alert when a carrier’s error rate climbs',
      'Build a smaller image on distroless',
      'Add a readiness check that means something',
      'Cap the response size of /tariffs',
      'Replace the hand-rolled router with axum',
    ],
    claudeMd: `# quotes

Freight quoting API for Tern. axum, sqlx, Postgres.

- \`cargo nextest run\` and \`cargo clippy -- -D warnings\` before anything is done.
- Money is \`Decimal\`. Never \`f64\`.
- Every migration must work with the previous release still running.
`,
    memories: [
      ['tariffs-are-immutable', 'project', 'A published tariff never changes; a correction is a new version', 'So anything keyed by carrier and version can be cached for good.'],
      ['no-unwrap-in-handlers', 'feedback', 'Handlers return ApiError; unwrap_used is denied', '**Why:** a panic took the whole worker down in June.'],
      ['money-is-decimal', 'feedback', 'Money is rust_decimal from the wire to the column', '**Why:** two invoices were a cent out, and the client noticed.'],
      ['migrations-on-deploy', 'project', 'Migrations run while the old release still serves', '**How to apply:** add, backfill, switch, then drop, each in its own release.'],
      ['load-test-first', 'feedback', 'Run scripts/load.sh with a slow carrier before merging', '**Why:** averages hid a two second p99.'],
      ['carrier-sandboxes', 'reference', 'Where each carrier’s sandbox is, and its rate limits', 'The limits are lower than in production and reset at midnight UTC.'],
    ],
    config: {
      '.claude/settings.json': { permissions: { allow: ['Bash(cargo nextest:*)', 'Bash(sqlx migrate info:*)'] } },
      '.claude/agents/load-tester.md': '---\nname: load-tester\ndescription: Loads the quote path with one carrier slowed down\n---\n\nRun scripts/load.sh and report p50, p99 and errors.\n',
      '.mcp.json': { mcpServers: { postgres: { command: 'mcp-postgres', args: ['--read-only', 'postgres://localhost/quotes'] } } },
    },
  },
  {
    ...RUST,
    dir: 'work/kiln/gateway',
    offset: 0.002,
    files: ['src/mqtt/outbox.rs', 'src/ota/mod.rs', 'src/sensors/modbus.rs', 'src/store.rs', 'deploy/gateway.service', 'Cargo.toml'],
    titles: [
      'Port the OTA updater to async',
      'Bound the MQTT outbox so an offline gateway survives',
      'Replay a day of telemetry to reproduce the leak',
      'Cross-compile for armv7 with a musl toolchain',
      'Reconnect with backoff after the modem resets',
      'Persist the outbox to SQLite in WAL mode',
      'Decode Modbus registers without allocating',
      'Restart only the task the watchdog finds stuck',
      'Sign firmware bundles with ed25519',
      'Shrink the binary below 4 MB',
      'Timestamp readings taken before the clock syncs',
      'Find why the serial port stays busy after reload',
      'Compress telemetry batches with zstd',
      'Validate the TOML config at boot',
      'Test the sensor drivers without hardware',
      'Keep readings when the disk fills up',
      'Serve a status page over USB',
      'Log to journald with structured fields',
      'Debounce the door sensor in software',
      'Run the integration tests under QEMU',
      'Cut idle CPU on the Pi Zero',
      'Provision a new gateway from a QR code',
    ],
    claudeMd: `# gateway

Runs on armv7 boxes in cold stores, often offline for hours.

- Cross-build with \`cargo zigbuild --target armv7-unknown-linux-musleabihf\`.
- Nothing may grow without a bound.
`,
    memories: [
      ['outbox-bounds', 'project', 'Offline, drop the oldest telemetry first, never an alarm', 'That is the backpressure policy: the box has 512 MB and no swap.'],
      ['no-network-in-tests', 'feedback', 'Tests use the fake broker, never a real one', '**Why:** CI once published to a customer’s topic.'],
      ['field-units', 'reference', 'Which firmware each site runs, and how to reach it', 'Two sites are still on the first board revision.'],
    ],
    config: {
      '.claude/commands/flash.md': '---\ndescription: Build and flash the bench unit\n---\n\nCross-build, copy over ssh, restart the unit and tail its log.\n',
      '.claude/settings.local.json': { permissions: { allow: ['Bash(cargo zigbuild:*)', 'Bash(ssh bench:*)'] } },
    },
  },
  {
    ...WEB,
    dir: 'work/kiln/fleet',
    offset: 0.15,
    files: ['src/map/Vehicles.tsx', 'src/live/socket.ts', 'src/alerts/Table.tsx', 'src/api/client.ts', 'package.json', 'vite.config.ts'],
    titles: [
      'Keep the map smooth with 4,000 vehicles',
      'Replace polling with server-sent events',
      'Virtualize the alerts table',
      'Cluster markers without losing the selected one',
      'Stop the route replay drifting from the clock',
      'Generate the API client from the OpenAPI schema',
      'Cut the JavaScript bundle by a third',
      'Draw geofences and save them as GeoJSON',
      'Show stale positions differently from live ones',
      'Make the date range picker work by keyboard',
      'Move server state to TanStack Query',
      'Fix the memory leak when switching depots',
      'Add a dark theme for the night shift',
      'Export a trip as GPX',
      'Cover the dispatch flow with Playwright',
      'Reconnect the socket when the laptop wakes',
      'Speed up first paint on a slow connection',
      'Group drivers by depot in the sidebar',
      'Show units the way each customer set them',
      'Migrate from Webpack to Vite',
    ],
    claudeMd: '# fleet\n\nDispatchers keep this open all day. `bun test`, then `bun run e2e`.\n',
    memories: [
      ['dispatchers-keyboard', 'user', 'Dispatchers work by keyboard with a headset on', 'Anything a mouse can do needs a key.'],
      ['map-budget', 'project', 'The map must hold 60 fps with every vehicle moving', '**How to apply:** update the layer once a frame, never once a message.'],
    ],
    config: {},
  },
  {
    ...RUST,
    dir: 'claudeman',
    offset: 0.3,
    files: ['src/scan.rs', 'src/search.rs', 'src/ui/draw.rs', 'src/export.rs', 'src/trash.rs', 'README.md'],
    titles: [
      'Search every session without parsing most lines',
      'Draw lists of thousands in a few milliseconds',
      'Move deleted sessions to a trash with undo',
      'Export a session to one self-contained page',
      'Decode project folder names back to paths',
      'Cache session summaries until their files change',
      'Follow a running session as it grows',
      'Fit the tab bar on an 80 column terminal',
      'Redact credentials before exporting',
      'Build static Linux binaries in CI',
      'Read subagent transcripts beside their session',
      'Keep the README’s animation sharp and small',
      'Refuse to delete a session that is running',
      'Copy on Windows through clip.exe',
      'Share the themes with obsession',
      'Count sizes on disk, not just lengths',
      'Look in a second Claude directory',
      'Read transcripts from older releases',
    ],
    claudeMd: '# claudeman\n\nA terminal interface for what Claude Code keeps. Browsing writes nothing under the Claude directory.\n',
    memories: [
      ['invented-content', 'feedback', 'Screenshots show invented sessions, never real ones', 'The repository is public.'],
    ],
    config: {},
  },
  {
    ...WEB,
    dir: 'work/fjord/shop',
    offset: 0.9,
    files: ['app/checkout/page.tsx', 'app/api/webhooks/stripe/route.ts', 'lib/stock.ts', 'lib/db.ts', 'package.json', 'next.config.ts'],
    titles: [
      'Make Stripe webhooks idempotent',
      'Fix the hydration mismatch on the cart badge',
      'Hold stock during checkout, release on timeout',
      'Revalidate product pages on demand',
      'Add Apple Pay to the payment element',
      'Validate the address form with Zod',
      'Cut Largest Contentful Paint on the product page',
      'Charge VAT correctly outside the EU',
      'Search products with Postgres full text',
      'Send order emails from a queue',
      'Move the shop to the App Router',
      'Stop discount codes applying twice',
      'Serve AVIF images with blurred placeholders',
      'Make checkout work without JavaScript',
      'Rate limit the sign-in route',
      'Sync inventory from the warehouse nightly',
      'Add an admin page for refunds',
      'Fix prices flickering between currencies',
      'Set a strict Content Security Policy',
      'Audit the checkout for accessibility',
    ],
    claudeMd: '# shop\n\nNext.js storefront for Fjord. Payments are Stripe; test with `stripe listen`.\n',
    memories: [
      ['webhooks-are-retried', 'project', 'Stripe retries for three days; handlers must run twice safely', '**How to apply:** record the event id in the same transaction as its effect.'],
      ['friday-freeze', 'feedback', 'Nothing ships to checkout after Thursday noon', '**Why:** the client runs weekend campaigns.'],
      ['copy-is-theirs', 'user', 'Marketing owns the wording; ask before changing it', 'Norwegian and English both.'],
    ],
    config: {},
  },
  {
    ...JS,
    dir: 'obsession',
    offset: 1.4,
    titles: [
      'Open a 40 MB export without freezing the tab',
      'Put wrapped lines back together in exports',
      'Test the parser against six Claude Code releases',
      'Keep indentation inside compact diffs',
      'Export a page that can export itself again',
      'Add a Tokyo Night theme',
      'Add keyboard shortcuts for themes and export',
      'Accept a file dropped on any screen',
      'Make back and forward work between sessions',
      'Highlight diffs beside their tool calls',
      'Shrink the static export to 33 KB',
      'Deploy to GitHub Pages from a workflow',
      'Show thinking time between replies',
      'Load the examples gallery lazily',
    ],
    claudeMd: '# obsession\n\nRenders `/export` files in the browser. No uploads, no runtime dependencies.\n',
    memories: [
      ['no-dependencies', 'project', 'The viewer ships with no runtime dependencies beyond Solid', 'An export has to work offline for years.'],
    ],
    config: {},
  },
  {
    ...JS,
    dir: 'bizlog',
    offset: 2.8,
    titles: [
      'Upload receipts over a flaky connection',
      'Match statement lines to logged receipts',
      'Fill in a known vendor’s category and payment',
      'Read debit and credit columns in CSV imports',
      'Pack the phone form’s chips edge to edge',
      'Fix the top bar overflowing at 700 pixels',
      'Check the IRS mileage rate table in CI',
      'Sync two phones without losing an entry',
      'Ask before discarding ticked lines',
      'Flag unfinished entries until they are complete',
      'Stop the Sheets schema from drifting',
      'Add estimated tax payments',
      'Install the app for offline use',
      'Localize dates and amounts',
    ],
    claudeMd: '# bizlog\n\nA phone app for a small business’s books, kept in the owner’s own Google Sheet.\n',
    memories: [
      ['no-backend', 'project', 'There is no server; everything stays in the user’s Drive', 'That is the point of the app.'],
    ],
    config: {},
  },
  {
    dir: 'dotfiles',
    lang: 'shell',
    offset: 6,
    files: ['zshrc', 'vimrc', 'tmux.conf', 'sway-config', 'README.md'],
    titles: [
      'Make the shell start in under 50 ms',
      'Port the vim config to Lua',
      'Load nvm only when it is first used',
      'Show battery and branch in the tmux status line',
      'Sign commits with an SSH key',
      'Prune merged branches with one git alias',
      'Share the sway config between two laptops',
      'Install everything from one bootstrap script',
      'Fix colours inside tmux over SSH',
      'Show timestamps in the fzf history search',
    ],
    claudeMd: '# dotfiles\n\nMust work on Arch and macOS alike.\n',
    memories: [],
    config: {},
  },
]

/** Short questions, scattered over the projects of their language. */
export const QUICK = {
  rust: [
    'Why is this future not Send?',
    'Explain this lifetime error',
    'Is this unsafe block sound?',
    'Pick between DashMap and a sharded Mutex',
    'Why does cargo rebuild everything?',
    'Turn this match into let-else',
    'Profile this with samply',
    'Review this diff before I push',
    'Find what pulls in OpenSSL',
    'Speed up the release build',
    'Replace lazy_static with LazyLock',
    'Make this error type less noisy',
    'Is Arc<str> worth it here?',
    'Why does this hang only in release?',
    'Upgrade to the 2024 edition',
    'Silence this clippy false positive properly',
  ],
  js: [
    'Why does this effect run twice?',
    'Type this generic without any',
    'Explain this Vite warning',
    'Is this regex catastrophic?',
    'Replace moment with Temporal',
    'Why is this test flaky on CI?',
    'Narrow this union safely',
    'Read this source-mapped stack trace',
    'Trim the Docker build context',
    'Turn on noUncheckedIndexedAccess',
    'Find the largest dependency',
    'Debounce this without a library',
  ],
  any: [
    'Write the changelog for this release',
    'Summarize yesterday’s commits',
    'Draft the pull request description',
    'Rebase onto main and resolve the conflicts',
    'Check the licenses of the new dependencies',
    'Bisect the failure that started on Monday',
  ],
}

/**
 * Where the word the demo searches for turns up, in the session with each title:
 * said by you or by Claude, thought, or found by a search of the code.
 */
export const SAID = {
  'Bound the MQTT outbox so an offline gateway survives': ['you', 'Offline, the outbox grows until the box dies. It needs backpressure, or to drop the oldest.'],
  'Keep the map smooth with 4,000 vehicles': ['claude', 'The socket hands React 900 updates a second with no backpressure. Applying them once a frame removes the jank.'],
  'Stream CSV rate imports into Postgres with COPY': ['claude', 'COPY gives backpressure for free: `send` waits when the server falls behind, so memory stays flat at 40 MB.'],
  'Port the OTA updater to async': ['grep', 'src/ota.rs:88: let (tx, rx) = unbounded_channel(); // no backpressure'],
  'Rate limit per API key with a token bucket': ['claude', 'A semaphore per carrier puts backpressure at the edge, instead of a queue that only grows.'],
  'Search every session without parsing most lines': ['thinking', 'Hits arrive from every core at once. Backpressure from the drawing thread would only slow the search, so the channel stays unbounded.'],
  'Make Stripe webhooks idempotent': ['claude', 'Answering 429 is backpressure Stripe understands: it retries on its own schedule, and nothing is lost.'],
  'Open a 40 MB export without freezing the tab': ['claude', 'Parsing in a worker, a chunk at a time, gives the page backpressure and keeps it responsive.'],
  'Replay a day of telemetry to reproduce the leak': ['you', 'Replay yesterday’s capture at 20x. Does the backpressure hold?'],
  'Upload receipts over a flaky connection': ['claude', 'Three uploads at a time is enough backpressure for a phone on 3G; the rest wait their turn.'],
  'Replace polling with server-sent events': ['you', 'What happens to SSE backpressure when a dispatcher’s laptop is asleep?'],
}

export const FOLLOWUPS = [
  'Add a test that fails without that.',
  'Is there a simpler way to write it?',
  'Run the whole suite, not just that module.',
  'What does this assume about its input?',
  'Split that into two commits.',
  'Does this change the public API?',
  'Measure it before and after.',
  'Good. Now the error path.',
]

export const REPLIES = {
  rust: {
    open: ['I’ll read how this works now before changing it.', 'Let me find the callers first.', 'I’ll reproduce it in a test.'],
    done: ['Done. `cargo nextest run` passes and clippy is quiet with `-D warnings`.', 'That is in place. The new test fails without the change.', 'Finished. No public signature changed.'],
    commands: ['cargo nextest run', 'cargo clippy --all-targets -- -D warnings', 'cargo build --release', 'cargo test --doc', 'git diff --stat'],
  },
  js: {
    open: ['I’ll see how the component does this today.', 'Let me look at what already handles this.', 'I’ll reproduce it in a test.'],
    done: ['Done. `bun test` passes and the types check.', 'That is in place. I checked it in the browser at phone width too.', 'Finished. The bundle is no larger.'],
    commands: ['bun test', 'bunx tsc --noEmit', 'bun run build', 'bun run lint', 'git diff --stat'],
  },
  shell: {
    open: ['I’ll check what the shell loads today.'],
    done: ['Done. It behaves the same on Arch and macOS.'],
    commands: ['zsh -i -c exit', 'shellcheck sh-base.sh', 'git diff --stat'],
  },
}

/** What is in the Claude directory besides sessions and memory. */
export const CLAUDE_FILES = {
  'CLAUDE.md': `## Languages and tooling

- Rust for anything long-running. Scripts and tooling in JavaScript, run with Bun.
- \`cargo clippy -- -D warnings\` and the tests pass before you call anything done.

## Changes

- Reproduce a bug before fixing it, and keep the test that did.
- No new dependency without saying what it replaces.
- Measure before optimizing, and show both numbers.

## Commits

- A plain sentence for a title. Say what was wrong and what was not tried.
- Never push or tag without asking.
`,
  'rules/rust.md': '---\npaths: ["**/*.rs"]\n---\n\n- `thiserror` in libraries, `anyhow` in binaries.\n- No guard is held across an `.await`.\n',
  'rules/typescript.md': '---\npaths: ["**/*.ts", "**/*.tsx"]\n---\n\n- No `any`. Parse what comes over the wire.\n',
  'settings.json': {
    model: 'opus',
    cleanupPeriodDays: 365,
    permissions: { allow: ['Bash(cargo:*)', 'Bash(bun test:*)', 'Bash(git diff:*)', 'Bash(git log:*)'], deny: ['Bash(git push --force:*)', 'Read(**/.env*)'] },
    hooks: { PostToolUse: [{ matcher: 'Edit|Write', hooks: [{ type: 'command', command: '~/.claude/hooks/format.sh' }] }] },
    statusLine: { type: 'command', command: '~/.claude/hooks/statusline.sh' },
  },
  'commands/bench.md': '---\ndescription: Benchmark this branch against main\n---\n\nRun the benches on both and show the difference.\n',
  'commands/release.md': '---\ndescription: Tag a release and write its notes\n---\n\nRead the log since the last tag.\n',
  'commands/standup.md': '---\ndescription: What happened yesterday, per client\n---\n\nRead yesterday’s commits in ~/work.\n',
  'agents/flake-hunter.md': '---\nname: flake-hunter\ndescription: Runs a test until it fails and says why\n---\n\nLoop the test with a seed and keep the first failure.\n',
  'agents/reviewer.md': '---\nname: reviewer\ndescription: Reads a diff for bugs before it is pushed\n---\n\nLook for mistakes, not style.\n',
  'skills/incident-notes/SKILL.md': '---\nname: incident-notes\ndescription: Turn logs and a timeline into incident notes\n---\n\nStart with what the customer saw.\n',
  'skills/safe-migrations/SKILL.md': '---\nname: safe-migrations\ndescription: Check a migration against a running release\n---\n\nLook for locks and dropped columns.\n',
  'hooks/format.sh': '#!/bin/sh\n# Format whatever was just written.\njq -r .tool_input.file_path | grep "\\.rs$" | xargs rustfmt --edition 2024\n',
  'hooks/statusline.sh': '#!/bin/sh\ngit branch --show-current\n',
  'plans/partition-the-quotes-table.md': '# Partition the quotes table by month\n\n1. Create the partitioned table beside the old one.\n2. Backfill in batches.\n3. Swap the names in one transaction.\n',
  'plans/ota-rollback.md': '# Roll back a failed update\n\nKeep two slots and boot the old one unless the new one reports in.\n',
  'plugins/installed_plugins.json': { version: 2, plugins: { 'rust-analyzer-lsp@official': [{ version: '1.0.0' }], 'typescript-lsp@official': [{ version: '1.0.0' }] } },
  'plugins/known_marketplaces.json': { official: { source: { source: 'github', repo: 'anthropics/claude-plugins-official' } } },
  '.claude.json': { numStartups: 1184, mcpServers: { playwright: { command: 'bunx', args: ['@playwright/mcp'] } } },
}
