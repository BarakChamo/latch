import { expect, mock, test } from 'claude-code/testing'

const NOW = 1_000_000

const check = (name: string, state: string, more = {}) => ({
  name,
  command: [name, '.'],
  directory: null,
  state,
  error: state === 'failed' ? 'src/api.ts(14,5): error TS2322: bad type' : '',
  checked_unix_ms: NOW - 12_000,
  ...more,
})

const record = (more = {}) => ({ running: {}, checks: [], caught: 0, fixed: 0, notice: null, ...more })

/** Starts a session whose record is `now()`, and returns what the band did outside itself. */
const start = async ($: any, on: any, now: () => unknown, store = {}) => {
  const clock = mock.clock(on, { now: NOW })
  mock.store(on, store)
  mock.env(on, { HOME: '/home/me' })
  const seen = { paths: [] as string[], prompts: [] as string[] }
  on('session.id', () => ({ value: 'abc' }))
  on('session.start', (_: unknown, e: any) => ({ cwd: e.cwd }))
  on('command.register', () => ({ value: { command: 'latch-band' } }))
  on('fs.read', (_: unknown, e: any) => {
    seen.paths.push(e.path)
    const value = now()
    if (value === undefined) throw new Error('missing')
    return { value: typeof value === 'string' ? value : JSON.stringify(value) }
  })
  on('prompt.submit', (_: unknown, e: any) => {
    seen.prompts.push(e.text)
    return { text: e.text }
  })
  on('ui.render', ($: any, e: any) => {
    const { Text } = $.ui.resolve(e)
    return <Text>nothing</Text>
  })
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await clock.advance(1_000)
  return { clock, seen }
}

const mount = ($: any, props = {}, surface = 'terminal') =>
  $.ui.mount({
    plugin: 'latch',
    component: 'AbovePrompt',
    surface,
    props: {
      hasSurvey: false,
      isCollapsed: false,
      isWorking: false,
      maxRows: 10,
      bodyColumns: 100,
      scroll: { offset: 0, bodyRows: 10 },
      view: {},
      ...props,
    },
  })

const words = async (ui: any) =>
  (await ui.findAll({ type: 'Text' })).map((one: any) => one.text).join(' ')

test('nothing is drawn before Latch has recorded something', async ($, on) => {
  const { seen } = await start($, on, () => undefined)
  expect(await words(await mount($))).toBe('nothing')
  expect(seen.paths[0]).toBe('/home/me/.claude/latch/activity-v1/abc.json')
})

test('a broken record draws nothing', async ($, on) => {
  await start($, on, () => '{')
  expect(await words(await mount($))).toBe('nothing')
})

test('running checks show their names and the time so far', async ($, on) => {
  const run = { names: ['eslint', 'tsc'], started_unix_ms: NOW - 7_000, expires_unix_ms: NOW + 60_000 }
  const { clock } = await start($, on, () => record({ running: { 12: run } }))
  const ui = await mount($, { isWorking: true })
  expect(await words(ui)).toContain('running eslint, tsc 8s')
  // A hook that was killed never says that it ended.
  await clock.advance(61_000)
  expect(await words(await mount($, { isWorking: true }))).toContain('eslint, tsc did not finish')
})

test('an interrupted check is not still running, and does not leave an earlier pass on show', async ($, on) => {
  const run = { names: ['tsc'], started_unix_ms: NOW, expires_unix_ms: NOW + 60_000 }
  await start($, on, () => record({ running: { 12: run }, checks: [check('tsc', 'passed')] }))
  expect(await words(await mount($, { isWorking: false }))).toContain('tsc did not finish')
})

test('the end of a turn waits for a fresh record', async ($, on) => {
  const run = { names: ['tsc'], started_unix_ms: NOW, expires_unix_ms: NOW + 60_000 }
  let now = record({ running: { 12: run } })
  const { clock } = await start($, on, () => now)
  await mount($, { isWorking: true })
  now = record({ checks: [check('tsc', 'passed')] })
  expect(await words(await mount($))).toContain('running tsc')
  await clock.advance(1_000)
  expect(await words(await mount($))).toContain('1 check passed')
})

test('passing checks are counted, on every surface', async ($, on) => {
  await start($, on, () => record({ checks: [check('eslint', 'passed'), check('tsc', 'passed')], caught: 5, fixed: 4 }))
  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile']) {
    const ui = await mount($, {}, surface)
    expect(await words(ui)).toContain('2 checks passed')
    expect(await words(ui)).toContain('caught 5 · fixed 4')
    expect(await ui.find({ type: 'Button', key: 'fix' })).toBeUndefined()
    await ui.unmount()
  }
})

test('a failure is offered to the person only when the agent is idle', async ($, on) => {
  const { clock, seen } = await start($, on, () => record({ checks: [check('tsc', 'failed'), check('eslint', 'passed')], caught: 1 }))
  const working = await mount($, { isWorking: true })
  expect(await words(working)).toContain('tsc failed, agent is fixing it')
  expect(await working.find({ type: 'Button', key: 'fix' })).toBeUndefined()
  await working.unmount()

  await mount($)
  await clock.advance(1_000)
  const idle = await mount($)
  expect(await words(idle)).toContain('tsc failed, waiting for you')
  await idle.press({ key: 'fix' })
  expect(seen.prompts).toHaveLength(1)
  expect(seen.prompts[0]).toContain('tsc .: src/api.ts(14,5): error TS2322: bad type')
  expect(seen.prompts[0]).not.toContain('eslint')
})

test('details list each check and close again', async ($, on) => {
  await start($, on, () => record({ checks: [check('tsc', 'failed', { directory: 'web' }), check('eslint', 'passed')] }))
  const ui = await mount($)
  expect(await words(ui)).not.toContain('error TS2322')
  await ui.press({ key: 'details' })
  expect(await words(ui)).toContain('tsc . in web')
  expect(await words(ui)).toContain('error TS2322')
  expect(await words(ui)).toContain('passed 13s ago')
  await ui.press({ key: 'details' })
  expect(await words(ui)).not.toContain('error TS2322')
})

test('a project without checks offers setup', async ($, on) => {
  const { seen } = await start($, on, () => record({ notice: { kind: 'no_checks' } }))
  const ui = await mount($)
  expect(await words(ui)).toContain('no checks in this project')
  await ui.press({ key: 'setup' })
  expect(seen.prompts[0]).toContain('setup_checks')
  const working = await mount($, { isWorking: true })
  expect(await words(working)).toContain('setting up checks')
})

test('held and unreadable config are explained', async ($, on) => {
  let now = record({ notice: { kind: 'config_changed' } })
  const { clock } = await start($, on, () => now)
  expect(await words(await mount($))).toContain('checks added, they start with your next prompt')
  now = record({ notice: { kind: 'config_error', text: 'latch.json: expected a comma' }, checks: [check('tsc', 'passed')] })
  await clock.advance(1_000)
  const ui = await mount($)
  expect(await words(ui)).toContain('config problem, checks did not run')
  await ui.press({ key: 'details' })
  expect(await words(ui)).toContain('latch.json: expected a comma')
})

test('neither a known failure nor an unfinished check is called a pass', async ($, on) => {
  let now = record({ checks: [check('tsc', 'known'), check('eslint', 'passed')] })
  const { clock } = await start($, on, () => now)
  expect(await words(await mount($))).toContain('no new failures')
  now = record({ checks: [check('tsc', 'incomplete'), check('eslint', 'passed')] })
  await clock.advance(1_000)
  expect(await words(await mount($))).toContain('tsc did not finish')
})

test('a narrow band drops the counts, then shortens, and keeps the button', async ($, on) => {
  await start($, on, () => record({ checks: [check('tsc', 'failed')], caught: 5, fixed: 4 }))
  const medium = await mount($, { bodyColumns: 64 })
  expect(await words(medium)).toContain('waiting for you')
  expect(await words(medium)).not.toContain('caught')
  await medium.unmount()
  const narrow = await mount($, { bodyColumns: 40 })
  expect(await words(narrow)).toContain('tsc failed')
  expect(await words(narrow)).not.toContain('waiting')
  expect(await narrow.find({ type: 'Button', key: 'fix' })).toBeDefined()
})

test('a survey and the off switch hide the band, and the switch is remembered', async ($, on) => {
  await start($, on, () => record({ checks: [check('tsc', 'passed')] }))
  expect(await words(await mount($, { hasSurvey: true }))).toBe('nothing')
  const run = () => $.command.run({ command: 'latch-band', args: '' })
  expect((await run()).text).toContain('off')
  expect(await words(await mount($))).toBe('nothing')
  // A new session reads the switch again.
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  expect(await words(await mount($))).toBe('nothing')
  expect((await run()).text).toContain('on')
  expect(await words(await mount($))).toContain('1 check passed')
})

test('a band turned off earlier stays off', async ($, on) => {
  await start($, on, () => record({ checks: [check('tsc', 'passed')] }), { isHidden: true })
  expect(await words(await mount($))).toBe('nothing')
})
