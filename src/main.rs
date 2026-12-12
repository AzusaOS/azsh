use std::os::unix::ffi::OsStringExt;

fn main() {
    let args = std::env::args_os().map(OsStringExt::into_vec).collect();
    let status = azsh::main(args);
    azsh::sys::exit(status);
}
