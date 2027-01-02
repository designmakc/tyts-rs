// The measures of examples/probe.rs for the old Tyts: its mt-worker.ts under Node 24. No texts, but for `answers`.
// node docs/translate-check/node-probe.mjs [one|both]      times and memory
// node docs/translate-check/node-probe.mjs answers <dir>   the answers kept in crates/tyts-translate/tests/data
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { Worker } from 'node:worker_threads'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const reference = path.join(root, 'reference')
const data = path.join(root, 'crates/tyts-translate/tests/data')
const model = name => path.join(os.homedir(), 'Library/Local/Tyts/models/ru', name)
const files = {
  'ru-en': { model: model('aa0efa194b3d-model.ruen.intgemm.alphas.bin'), lex: model('c944e753f298-lex.50.50.ruen.s2t.bin'), vocab: model('de8af5f87e23-vocab.ruen.spm') },
  'en-ru': { model: model('0ef9a209c5ed-model.enru.intgemm.alphas.bin'), lex: model('3587f93c10c1-lex.50.50.enru.s2t.bin'), vocab: model('56ee63e14e8c-vocab.enru.spm') },
}
const [what = 'one', folder] = process.argv.slice(2)
if (what === 'answers' && !folder) throw new Error('answers <dir>')
const lines = name => fs.readFileSync(path.join(data, name), 'utf8').trim().split('\n')

function memory(when) {
  const out = execFileSync('/usr/bin/footprint', ['-f', 'bytes', '-p', String(process.pid)]).toString()
  for (const [line, name] of [['phys_footprint:', 'now'], ['phys_footprint_peak:', 'peak']]) {
    const bytes = out.match(new RegExp(`${line}\\s+(\\d+)`))?.[1]
    if (bytes) console.log(`${when} ${name} MB\t${Math.round(bytes / 1048576)}`)
  }
}

if (what !== 'answers') memory('before')
const bergamot = path.join(reference, 'vendor/bergamot')
const worker = new Worker(path.join(reference, 'src/mt-worker.ts'), {
  workerData: { loader: path.join(bergamot, 'bergamot-translator.js'), wasm: path.join(bergamot, 'bergamot.wasm') },
})
let id = 0
const translate = (pair, sentences) =>
  new Promise((resolve, reject) => {
    worker.once('message', m => (m.type === 'done' ? resolve(m.translations) : reject(new Error('the translator failed'))))
    worker.postMessage({ type: 'translate', id: ++id, pair, files: files[pair], sentences })
  })
async function timed(name, work) {
  const start = performance.now()
  await work()
  const ms = performance.now() - start
  if (name) console.log(`${name} ms\t${Math.round(ms)}`)
  return ms
}

async function measure(pair, name) {
  const sentences = lines(name)
  await timed(`${pair} start and load`, () => translate(pair, ['.']))
  const times = []
  for (const sentence of sentences) times.push(await timed('', () => translate(pair, [sentence])))
  console.log(`${pair} mean ms\t${Math.round(times.reduce((a, b) => a + b) / times.length)}`)
  console.log(`${pair} worst ms\t${Math.round(Math.max(...times))}`)
  await timed(`${pair} ten`, () => translate(pair, sentences.slice(0, 10)))
  memory(pair)
}

if (what === 'answers') {
  for (const pair of ['ru-en', 'en-ru']) {
    const name = pair.replace('-', '')
    fs.writeFileSync(path.join(folder, `${name}.old.txt`), (await translate(pair, lines(`${name}.txt`))).join('\n') + '\n')
  }
} else {
  await measure('ru-en', 'fifteen.ru.txt')
  if (what === 'both') await measure('en-ru', 'fifteen.en.txt')
}
await worker.terminate()
if (what !== 'answers') memory('dropped')
