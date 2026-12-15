#![no_std]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn should_repeat(mode: u32, remaining_cycles: u32) -> u32 {
    match mode {
        1 => 1, // repeat forever
        2 if remaining_cycles > 1 => 1, // finite cycle count includes the play that just ended
        _ => 0,
    }
}
