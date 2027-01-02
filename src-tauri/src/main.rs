// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The speech engines' threads. This sets environment variables, so it runs
    // first, before any other thread starts.
    //
    // Phonon's engine runs on one CPU thread. This also sets RAYON_NUM_THREADS,
    // which Pokka's engine reads, and one thread is too slow for Pokka.
    xn::set_num_threads(1);
    // On a Mac, Pokka's engine picks the performance cores itself. Elsewhere, it
    // may take every CPU, and then one busy program makes it several times
    // slower, so leave one CPU free. Its own limit is 8 threads.
    std::env::remove_var("RAYON_NUM_THREADS");
    #[cfg(not(target_os = "macos"))]
    if let Ok(cpus) = std::thread::available_parallelism() {
        let threads = (cpus.get() - 1).clamp(1, 8);
        std::env::set_var("RAYON_NUM_THREADS", threads.to_string());
    }

    #[cfg(target_os = "linux")]
    {
        // DMABUF renderer causes crashes on various GPU/display server configurations
        // See: https://github.com/tauri-apps/tauri/issues/9394
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    parrot_app_lib::run()
}
