use anyhow::{ensure, Context};

const HEADER: &[u8] = b"\0asm\x01\0\0\0";
pub(super) const MEMORY_PAGES: u32 = 64;
pub(super) const TABLE_ELEMENTS: u32 = 1024;

pub(super) fn check_module(bytes: &[u8]) -> anyhow::Result<()> {
    let mut sections = bytes
        .strip_prefix(HEADER)
        .context("expected a binary WebAssembly module")?;
    let mut memory_seen = false;
    while let Some((&kind, rest)) = sections.split_first() {
        sections = rest;
        let size = number(&mut sections).context("invalid WebAssembly section size")? as usize;
        let (mut data, rest) = sections
            .split_at_checked(size)
            .context("truncated WebAssembly section")?;
        sections = rest;
        match kind {
            4 => {
                let count = number(&mut data).context("invalid WebAssembly table count")?;
                ensure!(count <= 1, "at most one extension table is supported");
                if count == 1 {
                    data = data
                        .strip_prefix(&[0x70])
                        .context("expected a funcref extension table")?;
                    check_limits(&mut data, TABLE_ELEMENTS)?;
                }
                ensure!(data.is_empty(), "unexpected extension table data");
            }
            5 => {
                ensure!(
                    number(&mut data) == Some(1),
                    "expected one extension memory"
                );
                check_limits(&mut data, MEMORY_PAGES)?;
                ensure!(data.is_empty(), "unexpected extension memory data");
                memory_seen = true;
            }
            _ => {}
        }
    }
    ensure!(memory_seen, "missing extension memory");
    Ok(())
}

fn check_limits(data: &mut &[u8], maximum: u32) -> anyhow::Result<()> {
    ensure!(
        number(data) == Some(1),
        "expected declared limits for a 32-bit, unshared resource"
    );
    let min = number(data).context("missing resource minimum")?;
    let max = number(data).context("missing resource maximum")?;
    ensure!(
        min <= max && max <= maximum,
        "extension resource exceeds its limit of {maximum}"
    );
    Ok(())
}

fn number(input: &mut &[u8]) -> Option<u32> {
    let mut value = 0;
    for shift in (0..=28).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        if shift == 28 && byte > 15 {
            return None;
        }
        value |= u32::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_limits_cover_browser_table_growth_and_linear_memory() {
        const BOUNDED_MEMORY: &[u8] = &[5, 4, 1, 1, 1, 64];
        let bounded_table = &[4, 5, 1, 0x70, 1, 1, 8];
        assert!(check_module(&[HEADER, bounded_table, BOUNDED_MEMORY].concat()).is_ok());
        let unbounded_table = &[4, 4, 1, 0x70, 0, 1];
        assert!(check_module(&[HEADER, unbounded_table, BOUNDED_MEMORY].concat()).is_err());
        let large_table = &[4, 6, 1, 0x70, 1, 1, 0x81, 8];
        assert!(check_module(&[HEADER, large_table, BOUNDED_MEMORY].concat()).is_err());
        let unbounded_memory = &[5, 3, 1, 0, 1];
        assert!(check_module(&[HEADER, unbounded_memory].concat()).is_err());
    }
}
