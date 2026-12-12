// macOS player host: windows and web views only work on the process's main thread, so this test has
// no harness and runs from its own `main` (the main thread). Elsewhere there is nothing to check.
#[cfg(target_os = "macos")]
fn main() {
    use std::sync::Arc;
    use ytune_service::player;
    let emit: player::Emit = Arc::new(|_| {});
    // no host in this process yet: no player, the same answer as before the port
    let e = player::start(std::env::temp_dir(), false, emit).err().expect("a player without a host");
    assert!(e.contains("browse-only"), "{e}");
    // the work runs on the worker thread and its exit code comes back; a second host only runs the work
    let code = player::macos::host_main(|| {
        if std::thread::current().name() != Some("ytune-main-work") {
            return 1;
        }
        if player::macos::host_main(|| 5) != 5 {
            return 2;
        }
        7
    });
    assert_eq!(code, 7);
    println!("macos_host: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
