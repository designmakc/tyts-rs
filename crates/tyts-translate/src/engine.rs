use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use wasmtime::{
    Cache, CacheConfig, Config, Func, Instance, Linker, Memory, MemoryType, Module, Ref, Result,
    Store, Table, TypedFunc, Val, format_err,
};

use crate::embind::{self, Bound, Class, Host, Structure};
use crate::{ModelFiles, TranslateError};

/// The memory the engine starts with, as in the old Tyts: 40 MB in pages of 64 KB.
const FIRST_PAGES: u32 = 640;

/// The translator and the models loaded into it. All its memory goes back when it is dropped.
pub struct Engine {
    /// None: the engine broke off in the middle of something, and what is left cannot be trusted.
    /// Its memory is already free.
    live: Option<Live>,
}

impl Engine {
    /// Compiles `bergamot.wasm`, which takes a while. With a folder for the `cache` (an absolute path)
    /// the machine code is kept there for the next start; a folder that does not work only costs the time.
    /// The folder must be the person's own: what lies there is run.
    pub fn new(wasm: &[u8], cache: Option<&Path>) -> Result<Engine, TranslateError> {
        let live = Live::new(wasm, cache).map_err(|_| TranslateError::Engine)?;
        Ok(Engine { live: Some(live) })
    }

    /// A pair that is already here is not loaded again.
    pub fn load(&mut self, from: &str, to: &str, files: &ModelFiles) -> Result<(), TranslateError> {
        let live = self.live.as_mut().ok_or(TranslateError::Stopped)?;
        let pair = (from.to_string(), to.to_string());
        if live.models.contains_key(&pair) {
            return Ok(());
        }
        // A file that is not there is found before the engine is touched.
        let open = |path| File::open(path).map_err(|e| TranslateError::Model(e.kind()));
        let model = open(&files.model)?;
        let lex = open(&files.lex)?;
        let vocabs = files
            .vocabs
            .iter()
            .map(open)
            .collect::<Result<Vec<_>, _>>()?;
        let config = config(&files.model);
        match live.model(from, to, &config, model, lex, vocabs) {
            Ok(model) => {
                live.models.insert(pair, model);
                Ok(())
            }
            Err(e) => {
                let kind = match e.downcast_ref::<std::io::Error>() {
                    Some(e) => e.kind(),
                    None if live.store.data().no_memory => ErrorKind::OutOfMemory,
                    None => ErrorKind::InvalidData,
                };
                self.live = None;
                Err(TranslateError::Model(kind))
            }
        }
    }

    /// As many answers as sentences, in the same order. An answer depends a little on its neighbours.
    pub fn translate(
        &mut self,
        from: &str,
        to: &str,
        sentences: &[String],
    ) -> Result<Vec<String>, TranslateError> {
        let live = self.live.as_mut().ok_or(TranslateError::Stopped)?;
        let pair = (from.to_string(), to.to_string());
        let model = *live.models.get(&pair).ok_or(TranslateError::NoPair)?;
        if sentences.is_empty() {
            return Ok(Vec::new());
        }
        live.translate(model, sentences).map_err(|_| {
            self.live = None;
            TranslateError::Stopped
        })
    }
}

/// The settings of Firefox: the likeliest word each time, no marks for quality.
fn config(model: &Path) -> String {
    let name = model.file_name().unwrap_or_default().to_string_lossy();
    let precision = if name.ends_with("intgemm8.bin") {
        "int8shiftAll"
    } else {
        "int8shiftAlphaAll"
    };
    format!(
        "beam-size: 1
normalize: 1.0
word-penalty: 0
max-length-break: 128
mini-batch-words: 1024
workspace: 128
max-length-factor: 2.0
skip-cost: true
cpu-threads: 0
quiet: true
quiet-translation: true
gemm-precision: {precision}
alignment: soft
"
    )
}

/// The running module. After an error of any call it must not be used again.
struct Live {
    store: Store<Host>,
    memory: Memory,
    table: Table,
    malloc: TypedFunc<u32, u32>,
    free: TypedFunc<u32, ()>,
    service: u32,
    /// Shared pointers to the models.
    models: HashMap<(String, String), u32>,
}

impl Live {
    fn new(wasm: &[u8], cache: Option<&Path>) -> Result<Live> {
        let mut config = Config::new();
        config.wasm_backtrace_max_frames(None);
        if let Some(folder) = cache {
            let mut settings = CacheConfig::new();
            settings.with_directory(folder);
            config.cache(Cache::new(settings).ok());
        }
        let engine = wasmtime::Engine::new(&config)?;
        let module = Module::new(&engine, wasm)?;
        let mut store = Store::new(&engine, Host::default());
        let pages = MemoryType::new(FIRST_PAGES, Some(embind::MOST_PAGES));
        let memory = Memory::new(&mut store, pages?)?;
        let mut linker = Linker::new(&engine);
        linker.define(&store, "env", "memory", memory)?;
        embind::link(&mut linker, &module, memory)?;
        let instance = linker.instantiate(&mut store, &module)?;
        embind::close_the_loop(&mut store, &instance)?;

        let mut live = Live {
            memory,
            table: table(&mut store, &instance)?,
            malloc: instance.get_typed_func(&mut store, "malloc")?,
            free: instance.get_typed_func(&mut store, "free")?,
            store,
            service: 0,
            models: HashMap::new(),
        };
        // The engine tells its classes here.
        instance
            .get_typed_func::<(), ()>(&mut live.store, "__wasm_call_ctors")?
            .call(&mut live.store, ())?;
        let options = live.zeros("BlockingServiceConfig")?;
        let shared = live.create("BlockingService", &[options])?;
        live.drop_zeros("BlockingServiceConfig", options)?;
        let get = live.class("BlockingService")?.get;
        live.service = live.call(get, &[shared])?;
        Ok(live)
    }

    fn model(
        &mut self,
        from: &str,
        to: &str,
        config: &str,
        model: File,
        lex: File,
        vocabs: Vec<File>,
    ) -> Result<u32> {
        // Each kind of file has its own alignment. The model takes the memory over.
        let model = self.file(model, 256)?;
        let lex = self.file(lex, 64)?;
        let list = self.create("AlignedMemoryList", &[])?;
        for vocab in vocabs {
            let vocab = self.file(vocab, 64)?;
            self.method("AlignedMemoryList", "push_back", list, &[vocab])?;
        }
        let texts = [self.text(from)?, self.text(to)?, self.text(config)?];
        let [from, to, config] = texts;
        let quality = 0;
        let created = self.create(
            "TranslationModel",
            &[from, to, config, model, lex, list, quality],
        )?;
        for text in texts {
            self.free.call(&mut self.store, text)?;
        }
        self.destroy("AlignedMemoryList", list)?;
        // The engine reads the files only for the first sentence: a bad one is to be found now.
        self.translate(created, &[".".into()])?;
        Ok(created)
    }

    /// Reads a file straight into the engine's memory: a copy on the way would double the peak.
    fn file(&mut self, mut file: File, alignment: u32) -> Result<u32> {
        let size = u32::try_from(file.metadata()?.len())?;
        let aligned = self.create("AlignedMemory", &[size, alignment])?;
        let view = self.method("AlignedMemory", "getByteArrayView", aligned, &[])?;
        let [size, at] = self.store.data_mut().take(view)?;
        let bytes = embind::part(self.memory.data_mut(&mut self.store), at, size)?;
        file.read_exact(bytes)?;
        Ok(aligned)
    }

    fn translate(&mut self, model: u32, sentences: &[String]) -> Result<Vec<String>> {
        let messages = self.create("VectorString", &[])?;
        let options = self.create("VectorResponseOptions", &[])?;
        // No quality, no alignment, no HTML.
        let plain = self.zeros("ResponseOptions")?;
        for sentence in sentences {
            let text = self.text(sentence)?;
            self.method("VectorString", "push_back", messages, &[text])?;
            self.free.call(&mut self.store, text)?;
            self.method("VectorResponseOptions", "push_back", options, &[plain])?;
        }
        self.drop_zeros("ResponseOptions", plain)?;

        let service = self.service;
        let args = [model, messages, options];
        let responses = self.method("BlockingService", "translate", service, &args)?;
        self.destroy("VectorString", messages)?;
        self.destroy("VectorResponseOptions", options)?;

        let mut translations = Vec::with_capacity(sentences.len());
        for i in 0..sentences.len() as u32 {
            // A copy, and ours to delete: the old Tyts left it in memory.
            let response = self.method("VectorResponse", "get", responses, &[i])?;
            let [response, _] = self.store.data_mut().take(response)?;
            let text = self.method("Response", "getTranslatedText", response, &[])?;
            translations.push(self.take_text(text)?);
            self.destroy("Response", response)?;
        }
        self.destroy("VectorResponse", responses)?;
        Ok(translations)
    }

    fn class(&self, name: &str) -> Result<&Class> {
        let class = self.store.data().classes.values().find(|c| c.name == name);
        class.ok_or_else(|| format_err!("no class {name}"))
    }

    fn structure(&self, name: &str) -> Result<&Structure> {
        let mut all = self.store.data().structures.values();
        let structure = all.find(|s| s.name == name);
        structure.ok_or_else(|| format_err!("no structure {name}"))
    }

    fn create(&mut self, class: &str, args: &[u32]) -> Result<u32> {
        let Bound { function, context } = self.class(class)?.create;
        self.call(function, &[&[context], args].concat())
    }

    fn destroy(&mut self, class: &str, object: u32) -> Result<()> {
        let destroy = self.class(class)?.destroy;
        self.call(destroy, &[object]).map(drop)
    }

    fn method(&mut self, class: &str, name: &str, object: u32, args: &[u32]) -> Result<u32> {
        let method = self.class(class)?.methods.get(name);
        let Bound { function, context } = *method.ok_or_else(|| format_err!("no {name}"))?;
        self.call(function, &[&[context, object], args].concat())
    }

    /// A structure with every field at zero or false: all that is used here.
    fn zeros(&mut self, structure: &str) -> Result<u32> {
        let Structure {
            create, setters, ..
        } = self.structure(structure)?;
        let (create, setters) = (*create, setters.clone());
        let at = self.call(create, &[])?;
        for Bound { function, context } in setters {
            self.call(function, &[context, at, 0])?;
        }
        Ok(at)
    }

    fn drop_zeros(&mut self, structure: &str, at: u32) -> Result<()> {
        let destroy = self.structure(structure)?.destroy;
        self.call(destroy, &[at]).map(drop)
    }

    /// Calls a function by its place in the engine's table. 0: it returns nothing.
    fn call(&mut self, function: u32, args: &[u32]) -> Result<u32> {
        let function: Option<Func> = match self.table.get(&mut self.store, function.into()) {
            Some(Ref::Func(function)) => function,
            _ => None,
        };
        let function = function.ok_or_else(|| format_err!("no such function"))?;
        let args: Vec<Val> = args.iter().map(|a| Val::I32(a.cast_signed())).collect();
        let mut out = [Val::I32(0)];
        let count = function.ty(&self.store).results().len().min(1);
        function.call(&mut self.store, &args, &mut out[..count])?;
        let out = out[0].i32().ok_or_else(|| format_err!("not a number"))?;
        Ok(out.cast_unsigned())
    }

    /// A text as the engine takes it: its size, then its bytes. To be freed.
    fn text(&mut self, text: &str) -> Result<u32> {
        let size = u32::try_from(text.len())?;
        let room = size.checked_add(4);
        let room = room.ok_or_else(|| format_err!("too long"))?;
        let at = self.malloc.call(&mut self.store, room)?;
        let (head, body) =
            embind::part(self.memory.data_mut(&mut self.store), at, room)?.split_at_mut(4);
        head.copy_from_slice(&size.to_le_bytes());
        body.copy_from_slice(text.as_bytes());
        Ok(at)
    }

    fn take_text(&mut self, at: u32) -> Result<String> {
        let memory = self.memory.data_mut(&mut self.store);
        let size = embind::word(memory, at)?;
        let bytes = embind::part(memory, at.wrapping_add(4), size)?;
        let text = String::from_utf8_lossy(bytes).into_owned();
        self.free.call(&mut self.store, at)?;
        Ok(text)
    }
}

fn table(store: &mut Store<Host>, instance: &Instance) -> Result<Table> {
    let table = instance.get_table(store, "__indirect_function_table");
    table.ok_or_else(|| format_err!("no table of functions"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_the_engine_is_refused() {
        // `\0asm`, version 1: a whole module with nothing in it.
        let empty = [0, b'a', b's', b'm', 1, 0, 0, 0];
        for wasm in [&b""[..], b"text", &empty[..6], &empty] {
            assert_eq!(Engine::new(wasm, None).err(), Some(TranslateError::Engine));
        }
    }
}
