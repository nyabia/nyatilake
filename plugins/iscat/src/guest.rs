use std::ptr::{addr_of, addr_of_mut};

const CAPACITY: usize = 64 * 1024;
static mut INPUT: [u8; CAPACITY] = [0; CAPACITY];
static mut OUTPUT: Vec<u8> = Vec::new();

#[no_mangle]
pub extern "C" fn input_buffer() -> *mut u8 {
    addr_of_mut!(INPUT).cast()
}

#[no_mangle]
pub extern "C" fn filter(len: usize) -> usize {
    if len > CAPACITY {
        return 0;
    }
    // Host owns a fresh, single-threaded instance for this call; no guest imports.
    let bytes = unsafe { std::slice::from_raw_parts(addr_of!(INPUT).cast::<u8>(), len) };
    let Ok(source) = std::str::from_utf8(bytes) else {
        return 0;
    };
    let output = super::compose(source).into_bytes();
    let len = output.len();
    unsafe {
        OUTPUT = output;
    }
    len
}

#[no_mangle]
pub extern "C" fn output_buffer() -> *const u8 {
    unsafe { (*addr_of!(OUTPUT)).as_ptr() }
}
