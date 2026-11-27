use std::ptr::{addr_of, addr_of_mut};

const CAPACITY: usize = 64 * 1024;
static mut INPUT: [u8; CAPACITY] = [0; CAPACITY];
static mut OUTPUT: Vec<u8> = Vec::new();

#[link(wasm_import_module = "nyatilake")]
extern "C" {
    fn register(event: u32, handler: u32) -> u32;
}

#[no_mangle]
pub extern "C" fn on_start(role: u32) -> u32 {
    match role {
        1 | 2 => unsafe { register(role, role) },
        _ => 1,
    }
}

#[no_mangle]
pub extern "C" fn on_stop() {
    unsafe {
        OUTPUT = Vec::new();
    }
}

#[no_mangle]
pub extern "C" fn input_buffer() -> *mut u8 {
    addr_of_mut!(INPUT).cast()
}

#[no_mangle]
pub extern "C" fn dispatch(handler: u32, len: usize) -> u64 {
    if len > CAPACITY {
        return 0;
    }

    // Calls are serialized by the host and the guest does not reenter here.
    let bytes = unsafe { std::slice::from_raw_parts(addr_of!(INPUT).cast::<u8>(), len) };
    let output = match handler {
        1 => std::str::from_utf8(bytes)
            .ok()
            .map(|source| super::compose(source).into_bytes()),
        2 => display(bytes),
        _ => None,
    };
    let Some(output) = output else { return 0 };
    let packed = ((output.as_ptr() as u64) << 32) | output.len() as u64;
    unsafe {
        OUTPUT = output;
    }
    packed
}

fn display(mut input: &[u8]) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(input.len());
    while !input.is_empty() {
        let len = u32::from_le_bytes(input.get(..4)?.try_into().ok()?) as usize;
        let (fragment, remaining) = input.get(4..)?.split_at_checked(len)?;
        let transformed = super::text(std::str::from_utf8(fragment).ok()?);
        output.extend_from_slice(&(transformed.len() as u32).to_le_bytes());
        output.extend_from_slice(transformed.as_bytes());
        input = remaining;
    }
    Some(output)
}
