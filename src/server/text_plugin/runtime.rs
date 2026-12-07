use super::limits;
use anyhow::{anyhow, ensure, Context};
use std::{sync::LazyLock, time::Duration};
use wasmtime::{
    Config, Engine, ExternType, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedFunc,
};

const MEMORY_BYTES: usize = 4 * 1024 * 1024;
const INPUT_BYTES: usize = 64 * 1024;
const START_FUEL: u64 = 200_000;

static ENGINE: LazyLock<anyhow::Result<Engine>> = LazyLock::new(|| {
    let mut config = Config::new();
    config
        .consume_fuel(true)
        .epoch_interruption(true)
        .wasm_multi_memory(false);
    let engine = Engine::new(&config)?;
    let ticker = engine.clone();
    std::thread::Builder::new()
        .name("extension-epoch".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(25));
            ticker.increment_epoch();
        })?;
    Ok(engine)
});

#[derive(Clone, Copy)]
pub(super) enum Role {
    Compose = 1,
    Display = 2,
}

struct Registration {
    event: u32,
    starting: bool,
    handler: Option<u32>,
    error: Option<&'static str>,
}

impl Registration {
    fn register(&mut self, event: u32, handler: u32) -> u32 {
        let error = if !self.starting {
            "registration outside on_start"
        } else if event != self.event {
            "event is unsupported in this module role"
        } else if self.handler.is_some() {
            "duplicate event registration"
        } else {
            self.handler = Some(handler);
            return 0;
        };
        self.error.get_or_insert(error);
        1
    }

    fn check(&self) -> anyhow::Result<()> {
        if let Some(error) = self.error {
            return Err(anyhow!(error));
        }
        Ok(())
    }
}

struct Host {
    limits: StoreLimits,
    registration: Registration,
}

pub(super) struct Guest {
    store: Store<Host>,
    memory: Memory,
    input: TypedFunc<(), u32>,
    dispatch: TypedFunc<(u32, u32), u64>,
    stop: Option<TypedFunc<(), ()>>,
    handler: u32,
}

impl Guest {
    pub(super) fn compile(bytes: &[u8]) -> anyhow::Result<Module> {
        limits::check_module(bytes)?;
        let engine = ENGINE.as_ref().map_err(|err| anyhow!("{err}"))?;
        let module = Module::new(engine, bytes)
            .map_err(|err| err.context("invalid extension WebAssembly"))?;
        let Some(ExternType::Memory(memory)) = module.get_export("memory") else {
            return Err(anyhow!("missing exported extension memory"));
        };
        ensure!(
            !memory.is_64()
                && !memory.is_shared()
                && memory
                    .maximum()
                    .is_some_and(|pages| pages <= (MEMORY_BYTES / 65536) as u64),
            "extension must declare a maximum of 4 MiB of wasm32 memory"
        );
        Ok(module)
    }

    pub(super) fn start(module: &Module, role: Role) -> anyhow::Result<Self> {
        let engine = module.engine();

        let mut linker: Linker<Host> = Linker::new(engine);
        linker.func_wrap(
            "nyatilake",
            "register",
            |mut caller: wasmtime::Caller<'_, Host>, event: u32, handler: u32| {
                caller.data_mut().registration.register(event, handler)
            },
        )?;
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_BYTES)
            .table_elements(1024)
            .instances(1)
            .memories(1)
            .tables(1)
            .build();
        let registration = Registration {
            event: role as u32,
            starting: false,
            handler: None,
            error: None,
        };
        let mut store = Store::new(
            engine,
            Host {
                limits,
                registration,
            },
        );
        store.limiter(|host| &mut host.limits);
        store.set_fuel(START_FUEL)?;
        store.set_epoch_deadline(4);
        let instance = linker.instantiate(&mut store, module)?;
        store.data().registration.check()?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .context("missing extension memory")?;
        let input = instance.get_typed_func::<(), u32>(&mut store, "input_buffer")?;
        let dispatch = instance.get_typed_func::<(u32, u32), u64>(&mut store, "dispatch")?;
        let stop = instance
            .get_export(&mut store, "on_stop")
            .map(|export| -> anyhow::Result<_> {
                Ok(export
                    .into_func()
                    .context("invalid on_stop export")?
                    .typed::<(), ()>(&store)?)
            })
            .transpose()?;
        let start = instance.get_typed_func::<u32, u32>(&mut store, "on_start")?;
        store.set_fuel(START_FUEL)?;
        store.set_epoch_deadline(4);
        store.data_mut().registration.starting = true;
        let status = start.call(&mut store, role as u32);
        store.data_mut().registration.starting = false;
        let registration = &store.data().registration;
        registration.check()?;
        ensure!(status? == 0, "extension on_start failed");
        let handler = registration
            .handler
            .context("extension did not register a handler")?;

        Ok(Self {
            store,
            memory,
            input,
            dispatch,
            stop,
            handler,
        })
    }

    pub(super) fn compose(&mut self, source: &str) -> anyhow::Result<String> {
        ensure!(source.len() <= INPUT_BYTES, "extension input too large");
        self.store.set_fuel(100_000 + source.len() as u64 * 1500)?;
        self.store.set_epoch_deadline(4);
        let input = self.input.call(&mut self.store, ())? as usize;
        self.memory
            .write(&mut self.store, input, source.as_bytes())?;
        let output = self
            .dispatch
            .call(&mut self.store, (self.handler, source.len() as u32))?;
        let start = (output >> 32) as usize;
        let len = output as u32 as usize;
        self.store.data().registration.check()?;
        ensure!(
            len > 0 && len <= source.len() * 4,
            "invalid extension output size"
        );
        let end = start
            .checked_add(len)
            .context("extension output overflow")?;
        let bytes = self
            .memory
            .data(&self.store)
            .get(start..end)
            .context("invalid extension output range")?;
        let output = std::str::from_utf8(bytes)?.to_owned();
        self.memory.data_mut(&mut self.store)[input..input + source.len()].fill(0);
        Ok(output)
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            if self.store.set_fuel(START_FUEL).is_ok() {
                self.store.set_epoch_deadline(4);
                let _ = stop.call(&mut self.store, ());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_registration_is_atomic_and_phase_bound() {
        let mut registration = Registration {
            event: Role::Compose as u32,
            starting: true,
            handler: None,
            error: None,
        };
        assert_eq!(registration.register(1, 7), 0);
        assert_ne!(registration.register(1, 11), 0);
        assert!(registration.check().is_err());
        registration.handler = None;
        registration.error = None;
        assert_ne!(registration.register(2, 7), 0);
        assert_eq!(registration.register(1, 7), 0);
        assert!(registration.check().is_err());
        registration.starting = false;
        registration.error = None;
        assert_ne!(registration.register(1, 8), 0);
        assert!(registration.check().is_err());
    }

    #[test]
    fn provisioned_module_starts_in_both_roles_and_reuses_the_compose_handler() {
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/iscat.wasm"));
        let module = Guest::compile(bytes).unwrap();
        let mut guest = Guest::start(&module, Role::Compose).unwrap();
        assert_eq!(
            guest
                .compose("나야? みんな morning @nana :banana: `banana`")
                .unwrap(),
            "냐냥? みんにゃ mornyan @nana :banana: `banana`"
        );
        assert_eq!(guest.compose("everyone").unwrap(), "everynyan");
        assert!(guest.compose(&"x".repeat(INPUT_BYTES + 1)).is_err());
        Guest::start(&module, Role::Display).unwrap();
    }
}
