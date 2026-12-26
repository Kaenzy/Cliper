// Builds the DLL and tells Tauri to put it into the installer. Run it before `tauri build`, from
// anywhere: node crates/game-hook/connect/prepare.mjs
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { join, relative } from 'node:path'

const folder = join(import.meta.dirname, '..')
const app = join(folder, '../../app')
execFileSync('cargo', ['build', '--release', '--locked', '-p', 'cliper-hook-dll'], { cwd: folder, stdio: 'inherit' })

const target = process.env.CARGO_TARGET_DIR ?? join(folder, 'target')
// A running game keeps the file open. So every version has its own name, or an update would fail.
const { version } = JSON.parse(readFileSync(join(app, 'package.json'), 'utf8'))
const dll = relative(join(app, 'src-tauri'), join(target, 'release/cliper_game_hook.dll')).replaceAll('\\', '/')
const config = join(target, 'tauri.json')
writeFileSync(config, JSON.stringify({ bundle: { resources: { [dll]: `cliper-game-hook-${version}.dll`, '../../crates/game-hook/minhook-license.txt': 'licenses/minhook.txt' } } }))
console.log(`Now build with: npm run tauri build -- --features game-hook --config ${config}`)
