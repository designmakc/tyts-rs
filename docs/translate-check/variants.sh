#!/bin/zsh
# Собирает временные варианты движка для чисел отчёта: размер программы и память модуля.
# ./docs/translate-check/variants.sh <новая папка>   (из корня репозитория; crates/ не меняется)
set -e
[[ -n $1 && ! -e $1 ]] || { echo "нужна папка, которой ещё нет"; exit 1; }
root=$PWD crate=$PWD/crates/tyts-translate
mkdir -p $1/src/bin $1/bins
cd $1
cp $root/Cargo.lock .
cp $crate/src/{engine,embind}.rs src/
# Из lib.rs остаются только движок и его типы.
sed -E '/^mod (embind|engine);/!{/^mod /d;}; /^pub use engine::/!{/^pub use /d;}' $crate/src/lib.rs > src/lib.rs
sed "s#tyts_translate#variants#; s#\.\./tests/data#$crate/tests/data#" $crate/examples/probe.rs > src/bin/probe.rs

cat > Cargo.toml <<'TOML'
[package]
name = "variants"
version = "0.1.0"
edition = "2024"
[workspace]
[features]
default = ["threads", "icu"]
threads = ["wasmtime/threads"]
icu = []
trace = []
[profile.release]
lto = "thin"
codegen-units = 1
strip = "symbols"
TOML
# Зависимости — только движка, threads включается отдельно.
echo '[dependencies]' >> Cargo.toml
grep -E '^(wasmtime|icu_)' $crate/Cargo.toml | sed 's/, "threads"\]/]/' >> Cargo.toml

echo 'fn main() { println!("{}", std::env::args().count()); }' > src/bin/empty.rs
cat > src/bin/engine.rs <<'RUST'
fn main() {
    let wasm = std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    let mut engine = variants::Engine::new(&wasm, Some(std::path::Path::new("/nowhere"))).unwrap();
    let files = variants::ModelFiles { model: "a".into(), lex: "a".into(), vocabs: vec![] };
    println!("{}", engine.load("a", "b", &files).is_ok());
    println!("{}", engine.translate("a", "b", &["a".into()]).is_ok());
}
RUST

DATA=$crate/tests/data python3 - <<'PY'
import os
def change(path, pairs):
    text = open(path).read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, old)
        text = text.replace(old, new)
    open(path, 'w').write(text)

change('src/embind.rs', [('fn sentences(body: &str, lang: &str) -> Result<Vec<u32>> {', '''#[cfg(not(feature = "icu"))]
fn sentences(body: &str, _: &str) -> Result<Vec<u32>> { Ok(vec![0, body.len() as u32]) }
#[cfg(feature = "icu")]
fn sentences(body: &str, lang: &str) -> Result<Vec<u32>> {''')])
change('src/engine.rs', [
    ('max-length-break: 128\n', 'max-length-break: {}\n'),
    ('mini-batch-words: 1024\n', 'mini-batch-words: {}\n'),
    ('workspace: 128\n', 'workspace: {}\n'),
    ('gemm-precision: {precision}\n', 'gemm-precision: {}\n'),
    ('alignment: soft\n"\n', 'alignment: soft\n", crate::knob("BREAK", "128"), crate::knob("WORDS", "1024"), crate::knob("SPACE", "128"), precision\n'),
    ('    models: HashMap<(String, String), u32>,\n}', '    models: HashMap<(String, String), u32>,\n    places: Vec<(u32, u32)>,\n}'),
    ('            models: HashMap::new(),\n', '            models: HashMap::new(),\n            places: Vec::new(),\n'),
    ('        file.read_exact(bytes)?;\n', '        file.read_exact(bytes)?;\n        self.places.push((at, size));\n'),
    ('        let quality = 0;\n', '        self.trace("files read");\n        let quality = 0;\n'),
    ('        self.translate(created, &[".".into()])?;\n', '''        self.trace("model created");
        self.translate(created, &[".".into()])?;
        self.trace("first translation");
        if crate::knob("HOLE", "") != "" {
            let before = self.memory.data_size(&self.store);
            let mut free = 0;
            for mb in 1..=80u32 {
                let at = self.malloc.call(&mut self.store, mb << 20)?;
                self.free.call(&mut self.store, at)?;
                if self.memory.data_size(&self.store) != before { break }
                free = mb;
            }
            println!("module: free block, MB\\t{free}");
        }
        for (i, (at, size)) in std::mem::take(&mut self.places).into_iter().enumerate() {
            if crate::knob("SPOIL", "").contains(&i.to_string()) {
                embind::part(self.memory.data_mut(&mut self.store), at, size)?.fill(0xAA);
            }
        }
'''),
    ('    fn class(&self, name: &str)', '''    fn trace(&self, when: &str) {
        if cfg!(feature = "trace") && crate::knob("TRACE", "") != "" {
            let memory = self.memory.data(&self.store);
            let used = memory.chunks(16384).filter(|page| page.iter().any(|b| *b != 0)).count();
            println!("module: {when}, size MB\\t{}", memory.len() >> 20);
            println!("module: {when}, with data MB\\t{}", (used * 16384) >> 20);
        }
    }

    fn class(&self, name: &str)'''),
])
change('src/embind.rs', [
    ('        let size = wanted.max(roomy)', '        let roomy = if crate::knob("GROW", "") == "exact" { 0 } else { roomy };\n        let size = wanted.max(roomy)'),
    ('            let grown = grow(&memory, &mut caller, wanted);\n', '''            let before = memory.data_size(&caller) as u32;
            let grown = grow(&memory, &mut caller, wanted);
            if cfg!(feature = "trace") && crate::knob("TRACE", "") != "" {
                let after = memory.data_size(&caller) as u32;
                println!("module: grows, KB: had, more wanted, got\\t{}\\t{}\\t{}", before >> 10, wanted.saturating_sub(before) >> 10, after >> 10);
            }
'''),
])
open('src/lib.rs', 'a').write('''
/// A setting of an experiment.
pub fn knob(name: &str, usual: &str) -> String {
    std::env::var(name).unwrap_or(usual.into())
}
''')
data = os.environ['DATA']
change('src/bin/probe.rs', [('    drop(engine);\n', '''    if variants::knob("CHECK", "") != "" {
        let all = [
            ("ru", "en", include_str!("%s/ruen.txt"), include_str!("%s/ruen.old.txt")),
            ("en", "ru", include_str!("%s/enru.txt"), include_str!("%s/enru.old.txt")),
        ];
        for (from, to, text, old) in &all[..if pairs == ["both"] { 2 } else { 1 }] {
            let text: Vec<String> = text.lines().map(String::from).collect();
            let got = engine.translate(from, to, &text)?;
            let same = got.iter().zip(old.lines()).filter(|(a, b)| a == b).count();
            println!("{from}-{to} answers the same\\t{same}");
        }
    }
    drop(engine);
''' % ((data,) * 4))])
PY

build() {  # build <программа> <имя> <возможности>
  cargo build -q --release --bin $1 --no-default-features --features "$3"
  cp $CARGO_TARGET_DIR/release/$1 bins/$2
}
build empty empty threads,icu
build engine engine threads,icu
build engine engine-without-icu threads
build engine engine-without-threads icu
build probe probe-trace threads,icu,trace
ls -l bins
