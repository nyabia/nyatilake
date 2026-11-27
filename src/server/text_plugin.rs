use std::sync::LazyLock;
use wasmtime::{Config, Engine, Instance, Module, Store, StoreLimitsBuilder};

static CAT_MODULE: LazyLock<wasmtime::Result<Module>> = LazyLock::new(|| {
    let mut config = Config::new();
    config.consume_fuel(true);
    let engine = Engine::new(&config)?;
    Module::new(
        &engine,
        include_bytes!(concat!(env!("OUT_DIR"), "/iscat.wasm")),
    )
});

fn apply(module: &Module, source: &str) -> anyhow::Result<String> {
    anyhow::ensure!(source.len() <= 65536, "plugin input too large");
    let limits = StoreLimitsBuilder::new()
        .memory_size(4 << 20)
        .instances(1)
        .memories(1)
        .build();
    let mut store = Store::new(module.engine(), limits);
    store.limiter(|limits| limits);
    store.set_fuel(100_000 + source.len() as u64 * 1500)?;
    let instance = Instance::new(&mut store, module, &[])?;
    let mem = instance
        .get_memory(&mut store, "memory")
        .ok_or_else(|| anyhow::anyhow!("no guest memory"))?;
    let input = instance
        .get_typed_func::<(), u32>(&mut store, "input_buffer")?
        .call(&mut store, ())?;
    mem.write(&mut store, input as usize, source.as_bytes())?;

    let size = instance
        .get_typed_func::<u32, u32>(&mut store, "filter")?
        .call(&mut store, source.len() as u32)? as usize;
    anyhow::ensure!(
        size <= source.len() * 4 && (source.is_empty() || size != 0),
        "invalid plugin output size"
    );
    let start = instance
        .get_typed_func::<(), u32>(&mut store, "output_buffer")?
        .call(&mut store, ())? as usize;
    let data = mem
        .data(&store)
        .get(
            start
                ..start
                    .checked_add(size)
                    .ok_or_else(|| anyhow::anyhow!("output overflow"))?,
        )
        .ok_or_else(|| anyhow::anyhow!("invalid plugin output address"))?;
    Ok(std::str::from_utf8(data)?.to_owned())
}

pub(crate) async fn cat(source: String) -> Result<String, dioxus::prelude::ServerFnError> {
    tokio::task::spawn_blocking(move || {
        let module = CAT_MODULE
            .as_ref()
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        apply(module, &source)
    })
    .await
    .map_err(super::db::internal)?
    .map_err(super::db::internal)
}

#[cfg(test)]
mod tests {
    #[test]
    fn authoring_guest_matches_the_display_plugin() {
        let input = "나야? みんな morning @nana :banana: `banana`";
        let actual = super::apply(super::CAT_MODULE.as_ref().unwrap(), input).unwrap();
        assert_eq!(actual, "냐냥? みんにゃ mornyan @nana :banana: `banana`");
    }
}
