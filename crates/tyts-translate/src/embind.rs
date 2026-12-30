//! What `bergamot.wasm` asks of its host. It is built with Emscripten: instead of plain exports it tells
//! its classes at the start through `_embind_register_*`. In a browser `bergamot-translator.js` listens;
//! here are the parts of it that the engine needs. Everything else is a trap, files and network included.

use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use icu_locale_core::LanguageIdentifier;
use icu_segmenter::SentenceSegmenter;
use icu_segmenter::options::SentenceBreakOptions;
use wasmtime::{Caller, ExternType, Func, Linker, Memory, Module, Result, bail, format_err};

const PAGE: u64 = 1 << 16;
/// The most memory the engine may take, as in the old Tyts.
pub const MOST_PAGES: u32 = 1 << 15;
/// Smaller handles are JavaScript's undefined, null, true and false.
const FIRST_HANDLE: u32 = 5;
/// The engine's own multiplication. Firefox has a faster one built in; no one else does.
const GEMM: [(&str, &str); 7] = [
    ("int8_prepare_a", "int8PrepareAFallback"),
    ("int8_prepare_b", "int8PrepareBFallback"),
    (
        "int8_prepare_b_from_transposed",
        "int8PrepareBFromTransposedFallback",
    ),
    (
        "int8_prepare_b_from_quantized_transposed",
        "int8PrepareBFromQuantizedTransposedFallback",
    ),
    ("int8_prepare_bias", "int8PrepareBiasFallback"),
    (
        "int8_multiply_and_add_bias",
        "int8MultiplyAndAddBiasFallback",
    ),
    ("int8_select_columns_of_b", "int8SelectColumnsOfBFallback"),
];

/// A function, by its place in the engine's table, and what it takes first: together they are a method.
#[derive(Clone, Copy, Default)]
pub struct Bound {
    pub function: u32,
    pub context: u32,
}

#[derive(Default)]
pub struct Class {
    pub name: String,
    pub create: Bound,
    pub methods: HashMap<String, Bound>,
    pub destroy: u32,
    /// From a shared pointer to the object.
    pub get: u32,
}

/// Plain values under names, such as options.
#[derive(Default)]
pub struct Structure {
    pub name: String,
    pub create: u32,
    pub destroy: u32,
    pub setters: Vec<Bound>,
}

/// What the engine has told of itself. The keys are its own numbers of the types.
#[derive(Default)]
pub struct Host {
    pub classes: HashMap<u32, Class>,
    pub structures: HashMap<u32, Structure>,
    /// In the order of `GEMM`; set as soon as the module is there.
    gemm: Vec<Func>,
    /// Values on their way to the host: the first two words of each and how many times it is held.
    values: Vec<([u32; 2], u32)>,
    /// The engine asked for more memory and did not get it.
    pub no_memory: bool,
}

impl Host {
    /// The places of released values are taken again.
    fn keep(&mut self, words: [u32; 2]) -> u32 {
        let free = self.values.iter().position(|(_, held)| *held == 0);
        let at = free.unwrap_or(self.values.len());
        match self.values.get_mut(at) {
            Some(value) => *value = (words, 1),
            None => self.values.push((words, 1)),
        }
        at as u32 + FIRST_HANDLE
    }

    fn held(&mut self, handle: u32) -> Option<&mut ([u32; 2], u32)> {
        let at = handle.checked_sub(FIRST_HANDLE)?;
        self.values.get_mut(at as usize).filter(|(_, n)| *n > 0)
    }

    /// Takes over a value the engine has returned.
    pub fn take(&mut self, handle: u32) -> Result<[u32; 2]> {
        let value = self.held(handle).ok_or_else(|| format_err!("no value"))?;
        value.1 -= 1;
        Ok(value.0)
    }

    fn class(&mut self, id: u32) -> Result<&mut Class> {
        let class = self.classes.get_mut(&id);
        class.ok_or_else(|| format_err!("an unknown class"))
    }

    fn structure(&mut self, id: u32) -> Result<&mut Structure> {
        let structure = self.structures.get_mut(&id);
        structure.ok_or_else(|| format_err!("an unknown structure"))
    }
}

/// A part of the engine's memory. Where it is comes from the engine, so it is checked.
pub fn part(memory: &mut [u8], at: u32, size: u32) -> Result<&mut [u8]> {
    let from = memory.get_mut(at as usize..);
    let part = from.and_then(|m| m.get_mut(..size as usize));
    part.ok_or_else(|| format_err!("outside of the memory"))
}

pub fn word(memory: &mut [u8], at: u32) -> Result<u32> {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(part(memory, at, 4)?);
    Ok(u32::from_le_bytes(bytes))
}

fn put(memory: &mut [u8], at: u32, words: &[u32]) -> Result<()> {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    part(memory, at, bytes.len() as u32)?.copy_from_slice(&bytes);
    Ok(())
}

/// A string up to its zero.
fn text(memory: &[u8], at: u32) -> Result<String> {
    let rest = memory.get(at as usize..).unwrap_or_default();
    match rest.iter().position(|b| *b == 0) {
        Some(end) => Ok(String::from_utf8_lossy(&rest[..end]).into_owned()),
        None => bail!("a string without an end"),
    }
}

/// Gives the engine its imports, all but the memory.
pub fn link(linker: &mut Linker<Host>, module: &Module, memory: Memory) -> Result<()> {
    classes(linker, memory)?;
    values(linker, memory)?;
    system(linker, memory)?;
    for import in module.imports().filter(|i| i.module() == "wasm_gemm") {
        let at = GEMM.iter().position(|(name, _)| *name == import.name());
        if let (Some(at), ExternType::Func(ty)) = (at, import.ty()) {
            linker.func_new(
                "wasm_gemm",
                import.name(),
                ty,
                move |mut caller, args, out| match caller.data().gemm.get(at) {
                    Some(own) => { *own }.call(&mut caller, args, out),
                    None => bail!("too early"),
                },
            )?;
        }
    }
    linker.define_unknown_imports_as_traps(module)
}

/// Finds the engine's own multiplication. Before anything of the engine runs.
pub fn close_the_loop(
    store: &mut wasmtime::Store<Host>,
    instance: &wasmtime::Instance,
) -> Result<()> {
    for (_, own) in GEMM {
        let own = instance.get_func(&mut *store, own);
        let own = own.ok_or_else(|| format_err!("no multiplication"))?;
        store.data_mut().gemm.push(own);
    }
    Ok(())
}

/// The engine tells what it has. Types of single values are not kept: the few in use are known.
fn classes(linker: &mut Linker<Host>, memory: Memory) -> Result<()> {
    linker.func_wrap(
        "env",
        "_embind_register_class",
        move |mut caller: Caller<Host>,
              id: u32,
              _pointer: u32,
              _const_pointer: u32,
              _base: u32,
              _: u32,
              _actual_type: u32,
              _: u32,
              _upcast: u32,
              _: u32,
              _downcast: u32,
              name: u32,
              _: u32,
              destroy: u32|
              -> Result<()> {
            let class = Class {
                name: text(memory.data(&caller), name)?,
                destroy,
                ..Class::default()
            };
            caller.data_mut().classes.insert(id, class);
            Ok(())
        },
    )?;
    linker.func_wrap(
        "env",
        "_embind_register_class_constructor",
        |mut caller: Caller<Host>,
         class: u32,
         _count: u32,
         _types: u32,
         _: u32,
         function: u32,
         context: u32|
         -> Result<()> {
            caller.data_mut().class(class)?.create = Bound { function, context };
            Ok(())
        },
    )?;
    linker.func_wrap(
        "env",
        "_embind_register_class_function",
        move |mut caller: Caller<Host>,
              class: u32,
              name: u32,
              _count: u32,
              _types: u32,
              _: u32,
              function: u32,
              context: u32,
              _virtual: u32|
              -> Result<()> {
            let name = text(memory.data(&caller), name)?;
            let methods = &mut caller.data_mut().class(class)?.methods;
            methods.insert(name, Bound { function, context });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "env",
        "_embind_register_smart_ptr",
        |mut caller: Caller<Host>,
         _id: u32,
         class: u32,
         _name: u32,
         _policy: u32,
         _: u32,
         get: u32,
         _: u32,
         _create: u32,
         _: u32,
         _share: u32,
         _: u32,
         _destroy: u32|
         -> Result<()> {
            caller.data_mut().class(class)?.get = get;
            Ok(())
        },
    )?;
    linker.func_wrap(
        "env",
        "_embind_register_value_object",
        move |mut caller: Caller<Host>,
              id: u32,
              name: u32,
              _: u32,
              create: u32,
              _: u32,
              destroy: u32|
              -> Result<()> {
            let structure = Structure {
                name: text(memory.data(&caller), name)?,
                create,
                destroy,
                setters: Vec::new(),
            };
            caller.data_mut().structures.insert(id, structure);
            Ok(())
        },
    )?;
    linker.func_wrap(
        "env",
        "_embind_register_value_object_field",
        |mut caller: Caller<Host>,
         id: u32,
         _name: u32,
         _type: u32,
         _: u32,
         _getter: u32,
         _getter_context: u32,
         _set_type: u32,
         _: u32,
         function: u32,
         context: u32|
         -> Result<()> {
            let setters = &mut caller.data_mut().structure(id)?.setters;
            setters.push(Bound { function, context });
            Ok(())
        },
    )?;
    linker.func_wrap("env", "_embind_finalize_value_object", |_id: u32| {})?;
    linker.func_wrap("env", "_embind_register_void", |_id: u32, _name: u32| {})?;
    linker.func_wrap("env", "_embind_register_emval", |_id: u32, _name: u32| {})?;
    linker.func_wrap("env", "_embind_register_std_string", |_: u32, _: u32| {})?;
    for name in [
        "_embind_register_std_wstring",
        "_embind_register_float",
        "_embind_register_memory_view",
    ] {
        linker.func_wrap("env", name, |_: u32, _: u32, _: u32| {})?;
    }
    for name in ["_embind_register_bool", "_embind_register_integer"] {
        linker.func_wrap("env", name, |_: u32, _: u32, _: u32, _: u32, _: u32| {})?;
    }
    linker.func_wrap(
        "env",
        "_embind_register_bigint",
        |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32, _: u32| {},
    )?;
    Ok(())
}

/// Values the engine wraps for JavaScript: a view of its memory (size, place) or an object (place).
fn values(linker: &mut Linker<Host>, memory: Memory) -> Result<()> {
    linker.func_wrap(
        "env",
        "_emval_take_value",
        move |mut caller: Caller<Host>, _type: u32, at: u32| -> Result<u32> {
            let (memory, host) = memory.data_and_store_mut(&mut caller);
            Ok(host.keep([word(memory, at)?, word(memory, at.wrapping_add(4))?]))
        },
    )?;
    linker.func_wrap(
        "env",
        "_emval_incref",
        |mut caller: Caller<Host>, handle: u32| {
            if let Some((_, held)) = caller.data_mut().held(handle) {
                *held += 1;
            }
        },
    )?;
    linker.func_wrap(
        "env",
        "_emval_decref",
        |mut caller: Caller<Host>, handle: u32| {
            if let Some((_, held)) = caller.data_mut().held(handle) {
                *held -= 1;
            }
        },
    )?;
    Ok(())
}

/// The little it needs of a system.
fn system(linker: &mut Linker<Host>, memory: Memory) -> Result<()> {
    let start = Instant::now();
    linker.func_wrap("env", "emscripten_get_now", move || {
        start.elapsed().as_secs_f64() * 1e3
    })?;
    linker.func_wrap("env", "_emscripten_date_now", || {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.unwrap_or_default().as_millis() as f64
    })?;
    linker.func_wrap("env", "_emscripten_get_now_is_monotonic", || 1)?;
    linker.func_wrap("env", "emscripten_get_heap_max", || {
        (u64::from(MOST_PAGES) * PAGE) as u32
    })?;
    linker.func_wrap(
        "env",
        "emscripten_resize_heap",
        move |mut caller: Caller<Host>, wanted: u32| -> u32 {
            let grown = grow(&memory, &mut caller, wanted);
            caller.data_mut().no_memory |= !grown;
            grown.into()
        },
    )?;
    linker.func_wrap(
        "env",
        "emscripten_memcpy_big",
        move |mut caller: Caller<Host>, to: u32, from: u32, size: u32| -> Result<u32> {
            let memory = memory.data_mut(&mut caller);
            part(memory, from, size)?;
            part(memory, to, size)?;
            memory.copy_within(from as usize..from as usize + size as usize, to as usize);
            Ok(to)
        },
    )?;
    // No variables of the environment.
    linker.func_wrap(
        "wasi_snapshot_preview1",
        "environ_sizes_get",
        move |mut caller: Caller<Host>, count: u32, size: u32| -> Result<u32> {
            let memory = memory.data_mut(&mut caller);
            put(memory, count, &[0])?;
            put(memory, size, &[0])?;
            Ok(0)
        },
    )?;
    linker.func_wrap(
        "wasi_snapshot_preview1",
        "environ_get",
        |_list: u32, _texts: u32| 0,
    )?;
    // Its only piece of JavaScript: cut a text into sentences.
    linker.func_wrap(
        "env",
        "emscripten_asm_const_int",
        move |mut caller: Caller<Host>, _code: u32, _types: u32, args: u32| -> Result<u32> {
            let mut arg = |i: u32| word(memory.data_mut(&mut caller), args.wrapping_add(4 * i));
            let (body, lang, count) = (arg(0)?, arg(1)?, arg(2)?);
            let (starts, ends) = (arg(3)?, arg(4)?);
            let body = text(memory.data(&caller), body)?;
            let lang = text(memory.data(&caller), lang)?;
            let bounds = sentences(&body, &lang)?;
            let sizes = bounds.len().saturating_sub(1);
            let malloc = caller.get_export("malloc").and_then(|m| m.into_func());
            let malloc = malloc.ok_or_else(|| format_err!("no malloc"))?;
            let malloc = malloc.typed::<u32, u32>(&caller)?;
            for (place, bounds) in [(starts, &bounds[..sizes]), (ends, &bounds[1..])] {
                let list = malloc.call(&mut caller, 4 * sizes as u32)?;
                let memory = memory.data_mut(&mut caller);
                put(memory, list, bounds)?;
                put(memory, place, &[list])?;
            }
            put(memory.data_mut(&mut caller), count, &[sizes as u32])?;
            Ok(0)
        },
    )?;
    Ok(())
}

/// Takes a fifth more than there is, so that growing is rare.
fn grow(memory: &Memory, caller: &mut Caller<Host>, wanted: u32) -> bool {
    let now = memory.data_size(&*caller) as u64;
    let wanted = u64::from(wanted);
    let most = u64::from(MOST_PAGES) * PAGE;
    if wanted > most {
        return false;
    }
    [5, 10, 20].into_iter().any(|share| {
        let roomy = (now + now / share).min(wanted + 96 * 1024 * 1024);
        let size = wanted.max(roomy).next_multiple_of(PAGE).min(most);
        memory
            .grow(&mut *caller, size.saturating_sub(now).div_ceil(PAGE))
            .is_ok()
    })
}

/// Where the sentences begin and end, in bytes: 0, the end of each. Same as `Intl.Segmenter` in the old Tyts.
fn sentences(body: &str, lang: &str) -> Result<Vec<u32>> {
    let lang = lang.parse::<LanguageIdentifier>().ok();
    let mut options = SentenceBreakOptions::default();
    options.content_locale = lang.as_ref();
    let segmenter =
        SentenceSegmenter::try_new(options).map_err(|_| format_err!("no rules of sentences"))?;
    let bounds = segmenter.as_borrowed().segment_str(body);
    Ok(bounds.map(|at| at as u32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_are_cut_as_in_the_old_tyts() {
        // The numbers are those of Intl.Segmenter in Node 24.
        assert_eq!(sentences("", "en").unwrap(), [0]);
        assert_eq!(
            sentences("Hi. It is Dr. Who! ok", "en").unwrap(),
            [0, 4, 14, 19, 21]
        );
        assert_eq!(sentences("Да. Нет", "ru").unwrap(), [0, 6, 12]);
        assert_eq!(sentences("τι; Καλά", "el").unwrap(), [0, 6, 14]);
        assert_eq!(sentences("τι; Καλά", "ru").unwrap(), [0, 14]);
        assert_eq!(sentences("好。好", "not a language").unwrap(), [0, 6, 9]);
    }

    #[test]
    fn a_released_value_gives_its_place_to_the_next() {
        let mut host = Host::default();
        let first = host.keep([1, 2]);
        let second = host.keep([3, 4]);
        assert_eq!(host.take(first).unwrap(), [1, 2]);
        assert!(host.take(first).is_err());
        assert_eq!(host.keep([5, 6]), first);
        assert_eq!(host.take(second).unwrap(), [3, 4]);
        assert!(host.take(0).is_err());
    }
}
