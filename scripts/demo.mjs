import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, statSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const isWindows = process.platform === 'win32'
const suffix = isWindows ? '.exe' : ''
const bitcoin = process.env.BITCOIND_EXE || 'bitcoind'
const npm = isWindows ? 'npm.cmd' : 'npm'
const children = []

function run(file, args, options = {}) {
  return execFileSync(file, args, { cwd: root, encoding: 'utf8', ...options })
}

function build() {
  const npmRun = (args) => run(npm, ['--prefix', 'web', ...args], { shell: isWindows, stdio: 'inherit' })
  const web = join(root, 'web')
  if (process.argv.includes('--reuse-web')) {
    if (!existsSync(join(web, 'dist', 'index.html'))) throw new Error('Build the dashboard before using --reuse-web.')
  } else {
    const installed = join(web, 'node_modules', '.package-lock.json')
    const lock = join(web, 'package-lock.json')
    if (!existsSync(installed) || statSync(installed).mtimeMs < statSync(lock).mtimeMs) {
      console.log('Installing dashboard dependencies…')
      npmRun(['ci', '--prefer-offline'])
    }
    npmRun(['run', 'build'])
  }
  run('cargo', ['build', '--workspace', '--locked'], { stdio: 'inherit' })
  const metadata = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--no-deps', '--locked']))
  return join(metadata.target_directory, 'debug')
}

async function freePort() {
  const listener = createServer()
  await new Promise((resolve, reject) => listener.once('error', reject).listen(0, '127.0.0.1', resolve))
  const { port } = listener.address()
  await new Promise((resolve, reject) => listener.close((error) => error ? reject(error) : resolve()))
  return port
}

function launch(file, args) {
  const child = spawn(file, args, { cwd: root, stdio: ['ignore', 'ignore', 'inherit'], windowsHide: true })
  const stopped = new Promise((resolve) => {
    child.once('exit', (code) => resolve(new Error(`${basename(file)} exited with status ${code}`)))
    child.once('error', resolve)
  })
  children.push({ child, stopped })
  return stopped
}

async function waitFor(check, service) {
  const deadline = Date.now() + 60_000
  let lastError
  while (Date.now() < deadline) {
    try {
      return await check()
    } catch (error) {
      lastError = error
      const stopped = await Promise.race([service, delay(250)])
      if (stopped) throw stopped
    }
  }
  throw lastError
}

async function demo(bin, home, signal) {
  const coreDir = join(home, 'core')
  mkdirSync(coreDir)
  const rpcPort = await freePort()
  signal.throwIfAborted()
  const rpcUrl = `http://127.0.0.1:${rpcPort}`
  const cookie = join(coreDir, 'regtest', '.cookie')
  const core = launch(bitcoin, ['-regtest', '-listen=0', '-networkactive=0', `-datadir=${coreDir}`, `-rpcport=${rpcPort}`])

  async function rpc(method, ...params) {
    const auth = Buffer.from(readFileSync(cookie, 'utf8').trim()).toString('base64')
    const response = await fetch(rpcUrl, {
      method: 'POST',
      headers: { authorization: `Basic ${auth}`, 'content-type': 'application/json' },
      body: JSON.stringify({ jsonrpc: '1.0', id: 1, method, params }),
      signal: AbortSignal.any([signal, AbortSignal.timeout(30_000)]),
    })
    const result = await response.json()
    if (!response.ok || result.error) throw new Error(result.error?.message || `RPC returned ${response.status}`)
    return result.result
  }

  await waitFor(() => rpc('getblockcount'), core)
  signal.throwIfAborted()
  const wallet = join(home, 'demo.sqlite')
  const chain = ['--network', 'regtest', '--wallet', wallet, '--rpc-url', rpcUrl, '--rpc-cookie', cookie]
  const cli = (...args) => run(join(bin, `signetvault${suffix}`), [...chain, ...args]).trim()
  const signers = [1, 2, 3].map((number) => join(home, `signer-${number}.key`))
  cli('init', ...signers.map((key) => cli('keygen', key)))
  const receive = cli('receive')
  for (let group = 0; group < 5; group++) await rpc('generatetoaddress', 21, receive)
  signal.throwIfAborted()
  cli('sync')
  const draft = join(home, 'draft.psbt64')
  cli('build', cli('receive'), '10000', '2', draft)
  const samples = signers.slice(0, 2).map((key, index) => {
    const file = join(home, `approval-${index + 1}.psbt64`)
    cli('sign', draft, key, file, '--yes')
    return file
  })

  const port = await freePort()
  signal.throwIfAborted()
  const url = `http://127.0.0.1:${port}`
  const api = launch(join(bin, `signetvault-api${suffix}`), [...chain, '--bind', `127.0.0.1:${port}`])
  const status = await waitFor(async () => {
    const response = await fetch(`${url}/api/status`, { signal: AbortSignal.any([signal, AbortSignal.timeout(3_000)]) })
    if (!response.ok) throw new Error(`Status returned ${response.status}`)
    return response.json()
  }, api)
  assert(status.initialized && status.wallet.network === 'regtest' && status.wallet.confirmed_sats > 0)
  console.log(`SignetVault demo at ${url}`)
  console.log(`Import ${samples[0]} and paste the contents of ${samples[1]} as the second approval.`)
  console.log('Use Ctrl+C to stop the demo.')
  throw await Promise.race([core, api])
}

function clean(home) {
  if (!existsSync(home)) return
  const resolved = realpathSync(home)
  assert.equal(dirname(resolved), realpathSync(tmpdir()))
  assert(basename(resolved).startsWith('signetvault-demo-'))
  rmSync(resolved, { recursive: true, maxRetries: 4, retryDelay: 100 })
}

run(bitcoin, ['--version'])
const bin = build()
const home = mkdtempSync(join(tmpdir(), 'signetvault-demo-'))
const stop = new AbortController()
const signal = new Promise((resolve) => {
  function shutdown() {
    stop.abort()
    resolve()
  }
  process.once('SIGINT', shutdown)
  process.once('SIGTERM', shutdown)
})
const task = demo(bin, home, stop.signal)
try {
  await Promise.race([task, signal])
} finally {
  for (const { child } of children) child.kill()
  await Promise.all(children.map(({ stopped }) => stopped))
  await Promise.allSettled([task])
  clean(home)
}
